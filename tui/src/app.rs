//! The interactive viewer: an Elm-style model / update / draw
//! loop on ratatui + crossterm.
//!
//! Display: the viewer renders into an inline region of the
//! terminal — no alternate screen, no new window. ratatui 0.30's
//! `Viewport::Inline` fixes its height at construction (there is
//! no public API to change it afterwards), and the plan requires
//! a content-adaptive height, so the region is managed directly
//! with `Viewport::Fixed`: anchored at the cursor row when the
//! program starts, resized as the content grows or shrinks, and
//! left in place on exit (the final frame stays in the
//! scrollback above the shell prompt). The visible behaviour is
//! the plan's inline viewport; only the mechanism differs.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crossterm::cursor::MoveTo;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::terminal::{self, ClearType};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use rrg::model::{FileOutline, Section};

use rrg::tier2::LazyProfiles;

use crate::ai;
use crate::ailog;
use crate::clipboard;
use crate::comments::CommentsData;
use crate::edit::{BufLine, EditState, LiveHighlights, Pending, SpanProvider, EDIT_HINT};
use crate::find::SearchState;
use crate::highlight::{self, FileHighlights, Group};
use crate::model::{self, EditRows, Node, Path, Row, RowKind};
use crate::outline;
use crate::rawfile::{default_new_file_ending, Ending, RawFile, RawLine};
use crate::state::PersistedState;
use crate::theme::{BorderStyle, LoadedTheme, PresetId, Theme, ThemeSet};

/// An in-progress edit-mode mouse drag (item 3): the
/// press position is the selection's fixed end, and the
/// active end follows the pointer. When the gesture began
/// as a double-click, `word` holds the run it selected:
/// dragging then extends word-wise from that run (the
/// fixed end flips to whichever edge of the run the
/// pointer is extending away from).
#[derive(Debug, Clone, Copy)]
struct EditDrag {
    anchor: (usize, usize),
    word: Option<((usize, usize), (usize, usize))>,
}

/// An in-progress left-press in view mode or the AI
/// panel (see `crate::textsel`): the press is recorded
/// on the way down, and what it *does* is decided on
/// the way up — a drag past the threshold becomes a
/// text selection and the click never happens, while
/// a plain release performs the click the press would
/// have performed on the way down before selections
/// existed (an outline section toggle, a thinking
/// header toggle). Row *selection* is not deferred:
/// it still lands on the press, exactly as before.
#[derive(Debug, Clone, Copy)]
struct PendingPress {
    region: crate::textsel::SelRegion,
    column: u16,
    row: u16,
    /// The outline row index a release-click would act
    /// on (outline presses only).
    outline_idx: Option<usize>,
    /// The press is the second half of a double-click:
    /// its release must not re-act (the first click
    /// already did) — the old press-time suppression,
    /// carried to the release.
    suppressed: bool,
    down_at: Instant,
}

/// One entry of the AI panel's transcript (see
/// `crate::ai` for the protocol and client). The
/// transcript is the panel's display record; the API
/// history in `AiPanel` is the wire record — the two
/// are kept in step by the send/finalize paths, not by
/// construction.
#[derive(Debug, Clone)]
enum AiEntry {
    /// A question the user sent (the typed text, or the
    /// default "Explain this section.").
    Question(String),
    /// The model's thinking: rendered dimmed under a
    /// one-line header, expanded while it streams,
    /// collapsed when the answer completes, and
    /// re-expandable (Enter on an empty input, or a
    /// click on the header).
    Thinking { text: String, expanded: bool },
    /// An answer (possibly partial, when cancelled).
    Answer {
        text: String,
        usage: Option<ai::Usage>,
        cancelled: bool,
    },
    /// A fetch notice, an error, or another panel-level
    /// fact, rendered muted.
    Notice(String),
}

/// The AI ask panel's state (Phase 1, explain only).
/// Per-file and in-memory only: nothing here is ever
/// persisted, and a reload from disk resets the
/// conversation (its context describes the old text).
#[derive(Default)]
pub struct AiPanel {
    /// The panel is rendered and owns the keys.
    open: bool,
    /// The config resolved at the last panel open (a
    /// fresh load each open, so an `ai.toml` edit takes
    /// effect on the next open).
    config: Option<ai::AiConfig>,
    /// The API history (user/assistant messages; the
    /// system message is rebuilt per send). The first
    /// user message carries the context block.
    history: Vec<ai::ChatMessage>,
    /// The transcript the panel renders.
    entries: Vec<AiEntry>,
    /// The follow-up input's text (one logical line;
    /// rendered wrapped to at most three lines).
    input: String,
    /// The input cursor, as a char index into `input`.
    input_cursor: usize,
    /// Transcript scroll: lines above the visible
    /// window. Clamped at draw time against the last
    /// rendered line count.
    scroll: usize,
    /// Stick to the transcript's bottom (streaming and
    /// sending set it; scrolling up clears it).
    follow: bool,
    /// The ask target captured when the conversation
    /// started (the section at the cursor, the gap
    /// block, or the outline text selection the ask
    /// was triggered with — snapshotted at the open),
    /// with its index path for the outline marker.
    /// Fixed for the conversation's life.
    target: Option<ai::Target>,
    target_path: Option<Path>,
    /// The in-flight request's event receiver and
    /// cancel flag, while one runs.
    rx: Option<Receiver<ai::AiEvent>>,
    cancel: Option<Arc<AtomicBool>>,
    /// Transcript entry indices of the in-flight turn's
    /// thinking / answer, while streaming.
    thinking_entry: Option<usize>,
    answer_entry: Option<usize>,
    /// NEED fetch rounds spent on the current question.
    fetch_rounds: usize,
    /// The model has used its fetches and been told to
    /// answer with what it has: the next completed reply
    /// is final even if it contains a NEED line.
    must_answer: bool,
    /// The current input already drew the over-cap
    /// warning; a second Enter sends anyway. Any input
    /// edit clears it.
    cap_warned: bool,
    /// The panel's inner rect from the last draw (the
    /// mouse hit test's ground truth).
    rect: Option<Rect>,
    /// The panel's outer rect from the last draw (the
    /// title row included): the text selection's panel
    /// region and the chip click's frame.
    outer_rect: Option<Rect>,
    /// Thinking-header rows from the last draw:
    /// (terminal row, entry index).
    thinking_hits: Vec<(u16, usize)>,
    /// Transcript line count / visible lines at the
    /// last draw — the scroll arithmetic's inputs.
    last_total: usize,
    last_visible: usize,
    /// The provider set the panel works with: the
    /// `ai.toml` list (refreshed at every open) merged
    /// with any providers the panel itself added that
    /// live in state (the file's entries win name
    /// clashes).
    providers: Vec<ai::Provider>,
    /// The shared system-prompt layer from `ai.toml`,
    /// carried into every resolved config.
    system_extra: String,
    /// The initial-context policy from `ai.toml`'s
    /// `context_policy` key, refreshed at every open
    /// and carried into every resolved config (see
    /// `ai::ContextPolicy`).
    context_policy: ai::ContextPolicy,
    /// Index into `providers` of the active provider.
    active_provider: usize,
    /// The provider/model switcher dropdown, while open.
    dropdown: Option<AiDropdown>,
    /// The in-flight `GET /models` receiver, and the
    /// provider name it was fetched for.
    models_rx: Option<Receiver<Result<Vec<ai::ModelInfo>, String>>>,
    models_for: Option<String>,
    /// Model lists fetched this session, per provider
    /// name (errors cached too: a failed provider is
    /// not re-fetched on every dropdown open).
    models_cache: Vec<(String, Result<Vec<ai::ModelInfo>, String>)>,
    /// The add-provider form, while open.
    form: Option<ProviderForm>,
    /// The key-setup notice has been shown for the
    /// current panel open (it is a notice inside the
    /// panel now, once per open — the panel itself
    /// always opens, so providers stay reachable).
    setup_notice_shown: bool,
    /// Research logging (opt-in; see `crate::ailog`):
    /// the session logger, created at the first panel
    /// open that finds a log directory configured.
    /// `None` — the default — changes nothing at all.
    log: Option<Arc<ailog::AiLogger>>,
    /// The `log_dir` from the most recent `ai.toml`
    /// load (the `GEV_AI_LOG_DIR` env var beats it
    /// when the logger is created).
    log_dir_cfg: Option<String>,
    /// The active turn's log id, while a turn runs,
    /// and the per-turn id sequence.
    log_turn: Option<u64>,
    log_turn_seq: u64,
    /// Request / retrieval counters within the
    /// active turn.
    log_req_seq: u64,
    log_ret_seq: u64,
    /// The in-flight request's dispatch instant, and
    /// when its first streamed event reached the
    /// panel — the app-side timings a cancellation
    /// claim reports (the worker's own are exact; a
    /// cancellation usually pre-empts them).
    log_req_started: Option<Instant>,
    log_first_event: Option<Instant>,
    /// The active turn saw a request error / hit the
    /// fetch cap: `turn_end` outcome inputs.
    log_turn_error: bool,
    log_turn_cap: bool,
}

/// The provider/model switcher dropdown's state: a
/// filter typed over the model list, and the selected
/// row's index into the item list (see
/// `Model::dropdown_items`).
#[derive(Debug)]
struct AiDropdown {
    filter: String,
    selected: usize,
}

/// One selectable row of the switcher dropdown.
#[derive(Debug, Clone, Copy, PartialEq)]
enum DropItem {
    /// A provider (index into `AiPanel::providers`).
    Provider(usize),
    /// The "+ add provider…" row.
    AddProvider,
    /// A model (index into the active provider's
    /// fetched list).
    Model(usize),
    /// The current effective model, shown alone when
    /// the fetch failed.
    CurrentModel,
}

/// The add-provider form's state: four text fields
/// (Name, Base URL, API key env var, Model), the
/// focused field, its cursor (a char index), and a
/// validation error to show. The form collects the key
/// env var's NAME only — never the key itself.
#[derive(Debug)]
struct ProviderForm {
    fields: [String; 4],
    field: usize,
    cursor: usize,
    error: Option<String>,
}

impl AiPanel {
    /// A request is streaming in.
    fn streaming(&self) -> bool {
        self.rx.is_some()
    }
}

/// A context length as the switcher shows it:
/// `262k ctx`, `1M ctx`, `128 ctx`.
fn fmt_ctx(n: u64) -> String {
    if n >= 1_000_000 && n % 1_000_000 == 0 {
        format!("{}M ctx", n / 1_000_000)
    } else if n >= 1_000 {
        format!("{}k ctx", n / 1_000)
    } else {
        format!("{n} ctx")
    }
}

/// The key-setup notice text for a config whose key
/// env var is unset: names the variable and the config
/// file, exactly as the Phase-1 status-line refusal
/// did — it now lives inside the panel.
fn ai_setup_notice(cfg: &ai::AiConfig) -> String {
    let path = ai::ai_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "~/.config/gev/ai.toml".to_string());
    format!(
        "AI isn't set up for {}: set {} in your shell (config: {path}) — or press Ctrl+P to switch provider",
        cfg.provider_name, cfg.api_key_env
    )
}

/// The interactive state (the Elm "model").
pub struct Model {
    /// The file's path (a clone of `outline.path`), kept
    /// separately for Step 1's save path.
    pub path: String,
    /// The file's raw-byte facts, captured at open (see
    /// `outline::Loaded::raw`). Step 1's save path splices
    /// and reconstructs through them, and their hash is the
    /// changed-on-disk guard's baseline.
    pub raw: Option<RawFile>,
    /// The file's outline (owns the section tree).
    pub outline: FileOutline,
    /// The file's normalized source lines.
    pub lines: Vec<String>,
    /// The display tree over `outline.sections`.
    pub nodes: Vec<Node>,
    /// The header row text: the file path plus any status badges
    /// (fallback / degraded / unknown language / outline
    /// warning).
    pub header: String,
    /// Step 0.5 syntax highlighting for the file, computed
    /// once at open (`None` for languages without a grammar —
    /// those render plain, as in Step 0).
    pub highlights: Option<FileHighlights>,
    /// The highlight theme in effect (built-in defaults, or
    /// the user's `theme.toml` overrides resolved at
    /// startup). Header-row and body-row spans alike are
    /// painted through it — there is one palette.
    pub theme: Theme,
    /// The theme file existed but did not parse, so `theme`
    /// is entirely the defaults; the header line badges it.
    pub theme_invalid: bool,
    /// The theme switcher: the preset set (five built-in
    /// looks plus the `Custom` slot the startup theme file
    /// resolved into) and which preset is active. `theme`
    /// and `theme_invalid` above are the active preset's
    /// rendered values, kept in sync by
    /// `sync_theme_from_set` whenever the active preset or
    /// the Custom slot changes (the `t` key, a live reload).
    pub theme_set: ThemeSet,
    /// Live reload of the Custom slot: the theme file's
    /// path (when one could be resolved) and the last seen
    /// `(mtime, len)` signature of it — `None` signature =
    /// the file is absent (or unreadable as metadata). The
    /// event loop stats the file once per poll tick and
    /// re-resolves it when the signature moves; see
    /// `poll_theme_file`.
    theme_path: Option<PathBuf>,
    theme_sig: Option<(SystemTime, u64)>,
    /// Persisted viewer state (see `crate::state`): the
    /// state file's path when this run persists its
    /// choices, and the `(preset, compact, comments)`
    /// triple the file is known to hold, so a write
    /// happens only when the effective triple actually
    /// moves. `main` attaches both for interactive runs
    /// only — `--dump` runs and tests never attach, so
    /// they neither read nor write state. The watcher
    /// above is unaffected: it keys on the theme file
    /// alone, never this one.
    state_path: Option<PathBuf>,
    state_known: Option<(PresetId, bool, bool)>,
    /// The AI slice of the persisted state: the panel's
    /// remembered provider/model choices, in the same
    /// write-through discipline as the triple above (a
    /// write happens when either moves). Names only —
    /// never a key.
    state_ai: crate::state::AiSlice,
    state_ai_known: Option<crate::state::AiSlice>,
    /// Which outline is on screen (see `ViewKind`).
    pub view: ViewKind,
    /// The comments view's data for the loaded file,
    /// computed lazily on the first `m` press (or by a
    /// state restore) and cached for the rest of the
    /// load; a reload / save-adopt invalidates it.
    comments: Option<CommentsData>,
    /// The inactive view's fold state, swapped with
    /// `expanded` on every view switch, so each view
    /// remembers its own folds while the other is shown.
    parked_expanded: HashSet<Path>,
    /// A low-comment-count refusal is armed: the next
    /// `m` press forces the comments view anyway. Any
    /// other keypress (or a file change) disarms it.
    comments_force: bool,
    /// Expanded sections, keyed by chain-head path.
    pub expanded: HashSet<Path>,
    /// Compact mode: the root line rows (source lines that
    /// belong to no top-level section) are omitted, so the
    /// root level is sections only. Sub-level body lines are
    /// unaffected. Set at startup by `--compact`, toggled
    /// live by the `c` key.
    pub compact: bool,
    /// The Step 1 edit buffer, when edit mode is active.
    pub edit: Option<EditState>,
    /// Clipboard text waiting to be emitted as OSC 52 by
    /// the event loop after the next completed draw (item
    /// 4). The model only records the payload; it never
    /// writes terminal output from a key handler, so the
    /// sequence cannot interleave with a ratatui frame.
    clipboard_payload: Option<String>,
    /// Step 1.5 live re-highlighting for the edit buffer:
    /// present exactly while `edit` is, splicing the buffer
    /// into `lines` and serving whole-file spans (see
    /// `edit::LiveHighlights`). Its baseline is reset by
    /// every save / reload that adopts a new file state.
    pub live: Option<LiveHighlights>,
    /// A status line rendered below the rows (the edit-mode
    /// hint, a discard prompt, an entry refusal notice).
    pub status: Option<String>,
    /// The find feature's state (see `crate::find`): the
    /// query, the search bar, and each scope's matches.
    /// Per-session only — it is never written to the
    /// state file (see `attach_state` for what is).
    pub search: SearchState,
    /// The AI ask panel's state (see `crate::ai`):
    /// config, conversation, transcript, in-flight
    /// request. Per-file, in-memory only.
    pub ai: AiPanel,
    /// The rendered-text selection (see
    /// `crate::textsel`): a mouse drag in view mode or
    /// in the AI panel, copied with Ctrl+C. Never set
    /// in edit mode (the buffer has its own selection).
    pub selection: Option<crate::textsel::TextSelection>,
    /// The selection's text, re-extracted from the
    /// frame buffer at every draw while a selection
    /// exists — the buffer is the ground truth of what
    /// is on screen, so the copy can never drift from
    /// the highlight.
    selection_text: String,
    /// An in-progress left-press whose click is
    /// deferred to the release (see `PendingPress`).
    press: Option<PendingPress>,
    /// The file was found non-writable at edit entry: the
    /// header carries the `[read-only]` badge and edit mode
    /// is refused.
    pub read_only: bool,
    /// Step 2 create session (`gev new <absent path>`):
    /// the target does not exist on disk, there is no
    /// outline (no sections at all), and the session opened
    /// directly in edit mode on a whole-file buffer (see
    /// `Model::create_session`). The header carries the
    /// `[new file]` badge. Leaving the session (clean Esc,
    /// or a confirmed discard) ends it — there is no view
    /// to return to — and nothing is written to disk until
    /// the first save (`save_create`): Ctrl+S writes the
    /// file and transitions the session to an ordinary
    /// view session on the new outline, clearing this flag.
    pub create: bool,
    /// The outline's tree-verification warning, stored (not
    /// just baked into the header) so `refresh_header` can
    /// rebuild the header with it.
    pub tree_warning: Option<String>,
    /// While editing: the terminal cursor's (row index,
    /// display column), recomputed on every rebuild.
    pub cursor_pos: Option<(usize, u16)>,
    /// The current visible rows (rebuilt whenever fold state
    /// changes — the single source of truth is tree + fold state).
    pub rows: Vec<Row>,
    /// Index of the selected row in `rows`.
    pub selected: usize,
    /// Index of the first row shown in the viewport.
    pub scroll: usize,
    /// The viewport rectangle in terminal coordinates.
    pub area: Rect,
    /// Last known terminal size (columns, rows).
    pub term_size: (u16, u16),
    /// Last left-click (time, row index), for treating a
    /// double-click as a single click (Step 0 has no distinct
    /// double-click action).
    last_click: Option<(Instant, usize)>,
    /// Last edit-mode left press (time, terminal column,
    /// terminal row), for double-click detection in edit
    /// mode (item 3: a second press on the SAME CELL within
    /// ~350 ms selects the run under the pointer). Kept
    /// separate from `last_click`: view mode keys its
    /// debounce on the row index, edit mode on the cell.
    last_edit_click: Option<(Instant, u16, u16)>,
    /// The in-progress edit-mode drag, if any (item 3).
    /// Set by a press inside the edit block, followed by
    /// Drag events, cleared by the button's release — and
    /// by anything that ends or refreshes the edit session
    /// (exit, reload, save), so a stale drag can never act
    /// on a buffer it did not start in.
    edit_drag: Option<EditDrag>,
}

/// Construct the live highlight provider for an edit
/// session — except for fallback languages (PowerShell /
/// Julia / HCL), which stay on the Static span provider:
/// the syntect pass is far too heavy to re-run per edit
/// pause (~250 ms over a 3,000-line file vs the live path's
/// 125 ms debounce), so their buffers render the at-open
/// spans for the whole session. This is a deliberate v1
/// decision, recorded in `docs/tui/STEP-0-PLAN.md`.
fn make_live(
    lang: &str,
    file_lines: Vec<String>,
    highlights: Option<&FileHighlights>,
    start_line: usize,
    orig_range: (usize, usize),
) -> Option<LiveHighlights> {
    if highlight::is_fallback_lang(lang) {
        None
    } else {
        Some(LiveHighlights::new(
            lang.to_string(),
            file_lines,
            highlights,
            start_line,
            orig_range,
        ))
    }
}

/// The view-mode footer hints: `(id, key, label)`. The
/// id is the name a theme's `[ui.hint_labels]` table
/// renames a label by (see `theme::HINT_IDS`); the key
/// always names the real binding — a theme can restyle
/// the segments and rename or hide the label, never the
/// key. Concatenated as `" {key} {label} "` a hint is
/// exactly the badge text the chrome pass introduced.
/// A clickable button in the find bar (see
/// `Model::bar_layout`): ▲ previous match, ▼ next match,
/// ✕ close-and-clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarButton {
    Prev,
    Next,
    Close,
}

/// The find bar rendered for one width: the line to draw,
/// the query cursor's cell column (when it fits), and the
/// buttons' hit regions as bar-local cell ranges.
struct BarLayout {
    line: Line<'static>,
    cursor_col: Option<usize>,
    hits: Vec<(BarButton, usize, usize)>,
}

const VIEW_HINTS: &[(&str, &str, &str)] = &[
    ("fold", "←/→", "fold"),
    ("edit", "Enter", "edit"),
    ("find", "/", "find"),
    ("ask", "a", "ask"),
    ("save", "Ctrl+S", "save"),
    ("compact", "c", "compact"),
    ("comments", "m", "comments"),
    ("theme", "t", "theme"),
    ("quit", "q", "quit"),
];

/// Which outline the viewer is showing: the physical
/// structure (the library's section tree) or the comments
/// view (Module B's section candidates, built by
/// `crate::comments`). The two views keep separate fold
/// state — switching swaps the active `expanded` set with
/// the parked one — and separate display trees (the
/// structure tree in `Model::nodes`, the comments tree in
/// the cached `CommentsData`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    Structure,
    Comments,
}

/// The edit-mode footer hints, same shape as `VIEW_HINTS`.
const EDIT_HINTS: &[(&str, &str, &str)] = &[
    ("save", "Ctrl+S", "save"),
    ("discard", "Esc", "discard"),
    ("copy", "Ctrl+C", "copy"),
    ("cut", "Ctrl+X", "cut"),
];

impl Model {
    pub fn new(loaded: outline::Loaded) -> Model {
        // No theme file is consulted here: the defaults
        // apply. `main` loads the real theme once at startup
        // and passes it to `with_theme`; tests therefore
        // never depend on the machine's `$HOME`.
        Model::with_theme(loaded, LoadedTheme::built_in())
    }

    pub fn with_theme(loaded: outline::Loaded, loaded_theme: LoadedTheme) -> Model {
        Model::with_options(loaded, loaded_theme, false)
    }

    /// `with_theme` plus the initial compact mode (the
    /// `--compact` startup flag; the `c` key toggles it live).
    pub fn with_options(
        loaded: outline::Loaded,
        loaded_theme: LoadedTheme,
        compact: bool,
    ) -> Model {
        let outline::Loaded {
            outline,
            lines,
            tree_warning,
            raw,
        } = loaded;
        let path = outline.path.clone();
        // The startup load becomes the switcher's Custom
        // slot; the active preset (Custom when a theme
        // file was there, Default otherwise) supplies the
        // rendered theme and the invalid flag. With no
        // file this is exactly the pre-switcher behaviour:
        // Default IS `Theme::built_in()`, flag clear.
        let theme_set = ThemeSet::from_loaded(&loaded_theme);
        let theme = theme_set.active_theme();
        let theme_invalid = theme_set.active_invalid();
        // The live-reload watch starts from the file's
        // current signature, so the first poll tick does
        // not mistake the startup state for a change.
        let theme_path = theme_set.custom_path().map(PathBuf::from);
        let theme_sig = theme_path.as_deref().and_then(file_signature);
        let mut header = model::header_line(&outline, tree_warning.as_deref());
        if theme_invalid {
            header.push_str("  [theme: invalid, using defaults]");
        }
        let stored_tree_warning = tree_warning;
        let expanded = HashSet::new();
        // Verification is advisory (see `outline::finish`): a
        // warning only badges the header; the tree is built and
        // rendered exactly as for a clean outline.
        let nodes = model::build_tree(&outline.sections);
        // Highlighting is computed once, here at open; the
        // row builder only reads the finished spans, so
        // scrolling and folding never re-highlight.
        let highlights = highlight::highlight_with_fallback(&outline.lang, &lines);
        let rows = model::visible_rows_mode(
            &header,
            &outline.sections,
            &nodes,
            &lines,
            &expanded,
            compact,
            highlights.as_ref(),
        );
        let selected = if rows.len() > 1 { 1 } else { 0 };
        Model {
            path,
            raw,
            outline,
            lines,
            nodes,
            header,
            highlights,
            theme,
            theme_invalid,
            theme_set,
            theme_path,
            theme_sig,
            state_path: None,
            state_known: None,
            state_ai: crate::state::AiSlice::default(),
            state_ai_known: None,
            view: ViewKind::Structure,
            comments: None,
            parked_expanded: HashSet::new(),
            comments_force: false,
            edit: None,
            clipboard_payload: None,
            live: None,
            status: None,
            search: SearchState::default(),
            ai: AiPanel::default(),
            selection: None,
            selection_text: String::new(),
            press: None,
            read_only: false,
            create: false,
            tree_warning: stored_tree_warning,
            cursor_pos: None,
            expanded,
            compact,
            rows,
            selected,
            scroll: 0,
            area: Rect::default(),
            term_size: (0, 0),
            last_click: None,
            last_edit_click: None,
            edit_drag: None,
        }
    }

    /// A Step 2 create session for a path that does not
    /// exist yet (`gev new <path>`; `main` routes only
    /// absent paths here — an existing path opens as a
    /// completely normal view session).
    ///
    /// Language detection reuses the loader's own pipeline:
    /// the path is run through `outline::outline_loaded`
    /// over empty content, so the language id is exactly the
    /// one the pipeline detects from the path's extension /
    /// filename (`detect_with_content` on empty text — no
    /// second mapping is invented here). The resulting
    /// outline has no sections and is never rendered as a
    /// view; it only carries the path and the detected
    /// language. The model's line set is the buffer's
    /// baseline: one empty line.
    ///
    /// The session opens directly in edit mode: an
    /// `EditState` over the whole future file — the
    /// degenerate Step 1 case, buffer range = the whole
    /// file (lines 1..=1 at open, one empty unterminated
    /// line), depth 0 (every buffer line is a root-level
    /// line, so no indent), cursor at the top. Its `path`
    /// is the empty path: no section owns the buffer, and
    /// `rebuild`'s create branch renders it without the
    /// section-splice machinery. Byte facts are synthesised
    /// for the not-yet-existing file: no BOM, and the
    /// buffer's dominant ending is the OS-conventional one
    /// (`rawfile::default_new_file_ending`), so split lines
    /// take it via the editor's ordinary Policy B rules.
    /// The live highlight provider's baseline is that one
    /// empty line, so its splice is just the buffer text.
    ///
    /// Nothing is written to disk here: the file only
    /// appears at the first save (`save_create`), and
    /// discarding the session before that leaves no file.
    pub fn create_session(path: String, loaded_theme: LoadedTheme, compact: bool) -> Model {
        let profiles = LazyProfiles::new(None);
        let (outline, _empty_lines) = outline::outline_loaded(&path, b"", "", &profiles);
        let mut model = Model::with_options(outline::finish(outline, Vec::new()), loaded_theme, compact);
        model.path = path;
        model.create = true;
        // The virtual file is one empty line (the buffer's
        // baseline), whatever the empty load produced.
        model.lines = vec![String::new()];
        model.highlights = highlight::highlight_with_fallback(&model.outline.lang, &model.lines);
        // Synthesised raw facts for the absent file: no
        // BOM, one empty unterminated line, the hash of the
        // empty byte string. (Stage 2's first save replaces
        // these with the written bytes' real facts.)
        model.raw = Some(RawFile {
            bom: false,
            lines: vec![RawLine {
                text: String::new(),
                ending: Ending::None,
            }],
            hash: rrg::rules::fnv1a_hex(b""),
        });
        let state = EditState::new(
            Vec::new(),
            1,
            (1, 1),
            vec![BufLine {
                text: String::new(),
                ending: Ending::None,
            }],
            0,
            0,
            0,
            Some(default_new_file_ending()),
            None,
        );
        model.live = make_live(
            &model.outline.lang,
            model.lines.clone(),
            model.highlights.as_ref(),
            state.start_line,
            state.orig_range,
        );
        model.edit = Some(state);
        model.status = Some(EDIT_HINT.to_string());
        model.refresh_header();
        model.rebuild();
        model
    }

    /// The height cap: at most ~80% of the terminal height.
    fn cap(&self) -> u16 {
        ((self.term_size.1 as u32 * 4 / 5) as u16).max(1)
    }

    /// Chrome pass stage 2: the frame is drawn when the
    /// theme's border is not `None`.
    fn framed(&self) -> bool {
        self.theme.ui().border != BorderStyle::None
    }

    /// The effective status *message*: in edit mode the
    /// plain `EDIT_HINT` status is the hint state, not a
    /// message — it is represented by the edit-mode hint
    /// badges when footer hints are on, and by the plain
    /// hint line when they are off. Every other status
    /// string (pending prompts included) is a message.
    fn effective_status(&self) -> Option<&str> {
        match self.status.as_deref() {
            Some(s) if self.edit.is_some() && s == EDIT_HINT => None,
            other => other,
        }
    }

    /// True when the footer carries content of its own:
    /// an effective status message, or the hint badges
    /// (`footer_hints` on).
    fn footer_active(&self) -> bool {
        self.effective_status().is_some() || self.theme.ui().footer_hints
    }

    /// True when a footer/status row is rendered at all.
    /// This is `footer_active` plus the one legacy case:
    /// hints off in edit mode, where `EDIT_HINT` still
    /// renders as the plain status line exactly as before
    /// the chrome pass (and still occupies a row).
    fn has_footer_row(&self) -> bool {
        self.footer_active() || self.status.as_deref() == Some(EDIT_HINT)
    }

    /// The index of the first row actually rendered in the
    /// content rect. Unframed this is `scroll`; framed, the
    /// FileHeader row (index 0) lives in the border title,
    /// so at `scroll == 0` rendering starts at row 1, and
    /// once scrolled the header is already past, so
    /// rendering starts at `scroll`. The single mapping
    /// used by draw, the terminal cursor and both mouse
    /// paths, so they cannot drift.
    fn first_rendered_index(&self) -> usize {
        if self.framed() {
            self.scroll.max(1).min(self.rows.len())
        } else {
            self.scroll.min(self.rows.len())
        }
    }

    /// The content rect's origin in terminal coordinates:
    /// the outer area inset by the border when framed.
    fn content_origin(&self) -> (u16, u16) {
        let inset = if self.framed() { 1 } else { 0 };
        (
            self.area.x.saturating_add(inset),
            self.area
                .y
                .saturating_add(inset)
                .saturating_add(if self.search.bar_open { 1 } else { 0 }),
        )
    }

    /// The content rect's width: the outer width minus the
    /// border columns when framed.
    fn content_width(&self) -> u16 {
        if self.framed() {
            self.area.width.saturating_sub(2)
        } else {
            self.area.width
        }
    }

    /// The terminal width the edit buffer soft-wraps
    /// against: the content width (the border columns are
    /// not text columns). `0` stays `0` — the width is
    /// unknown then and wrapping stays disabled. A known
    /// width is floored at 10 columns so the wrap
    /// segmentation never degenerates on a tiny terminal.
    fn edit_term_cols(&self) -> usize {
        if self.term_size.0 == 0 {
            return 0;
        }
        let cols = (self.term_size.0 as usize).saturating_sub(if self.framed() { 2 } else { 0 });
        cols.max(10)
    }

    /// The viewport height the content currently wants.
    /// Framed, the FileHeader row moves into the border
    /// title, so the display rows are `rows - 1`, plus the
    /// two border rows, plus one footer row when a footer
    /// renders. With border `none`, hints off and no
    /// backgrounds this is exactly the pre-chrome formula
    /// (rows + 1 when a status — `EDIT_HINT` included — is
    /// present, rows otherwise).
    pub fn desired_height(&self) -> u16 {
        let content_rows = self
            .rows
            .len()
            .saturating_sub(if self.framed() { 1 } else { 0 });
        let total = content_rows
            + if self.framed() { 2 } else { 0 }
            + if self.has_footer_row() { 1 } else { 0 }
            + if self.search.bar_open { 1 } else { 0 }
            + if self.ai.open { self.panel_rows() } else { 0 };
        (total.min(self.cap() as usize) as u16).max(1)
    }

    /// Rebuild the header text from the outline plus the
    /// current badges (tree warning, invalid theme,
    /// `[read-only]`).
    fn refresh_header(&mut self) {
        let mut header = model::header_line(&self.outline, self.tree_warning.as_deref());
        if self.theme_invalid {
            header.push_str("  [theme: invalid, using defaults]");
        }
        if self.read_only {
            header.push_str("  [read-only]");
        }
        if self.view == ViewKind::Comments {
            header.push_str("  [comments]");
        }
        if self.create {
            header.push_str("  [new file]");
        }
        self.header = header;
    }

    /// The section roots of the view on screen: the
    /// outline's own sections in structure view, the
    /// cached synthetic sections in comments view (the
    /// cache is always populated before the view can be
    /// entered; the fallback is defensive only).
    fn active_sections(&self) -> &[rrg::model::Section] {
        match self.view {
            ViewKind::Structure => &self.outline.sections,
            ViewKind::Comments => match &self.comments {
                Some(data) => &data.sections,
                None => &self.outline.sections,
            },
        }
    }

    /// The display tree of the view on screen (the
    /// companion to `active_sections`).
    fn active_nodes(&self) -> &[Node] {
        match self.view {
            ViewKind::Structure => &self.nodes,
            ViewKind::Comments => match &self.comments {
                Some(data) => &data.nodes,
                None => &self.nodes,
            },
        }
    }

    fn rebuild(&mut self) {
        self.note_find_staleness();
        let edit_search = self.edit_search_lines();
        // Create session (Step 2): there is no outline to
        // splice the buffer into — the rows are the header
        // plus the whole-file buffer's rows, rendered by the
        // same `EditState::render_block` (through the live
        // span provider) a section buffer uses. The gutter
        // width derives from the buffer's baseline (one
        // line) plus its live delta, i.e. the buffer's
        // current line count.
        if self.create {
            let width = model::gutter_width(
                self.lines.len(),
                self.edit.as_ref().map_or(0, |e| e.delta()),
            );
            // Soft wrap: the buffer renders (and its cursor
            // / ↑↓ movement maps) against the terminal's
            // current width.
            let term_cols = self.edit_term_cols();
            if let Some(edit) = &mut self.edit {
                edit.set_layout(width, term_cols);
            }
            if let (Some(edit), Some(live)) = (self.edit.as_ref(), self.live.as_mut()) {
                live.observe_version(edit.version, Instant::now());
            }
            let mut rows = vec![Row {
                text: self.header.clone(),
                kind: RowKind::FileHeader,
                spans: Vec::new(),
                reversed: None,
                search: Vec::new(),
            }];
            match &self.edit {
                Some(edit) => {
                    let provider = match &self.live {
                        Some(live) => SpanProvider::live(live),
                        None => SpanProvider::new(None, edit.start_line, edit.orig_line_count()),
                    };
                    rows.extend(edit.render_block(width, &provider, &edit_search));
                    // Selection and the terminal cursor follow
                    // the buffer cursor's DISPLAY row (row 0 is
                    // the header, the buffer's display rows —
                    // wrap segments included — follow it).
                    let (offset, col) = edit.cursor_display_pos(width);
                    self.selected = 1 + offset;
                    self.cursor_pos = Some((self.selected, col as u16));
                }
                None => {
                    self.selected = 0;
                    self.cursor_pos = None;
                }
            }
            self.rows = rows;
            self.clamp_scroll();
            return;
        }
        // Gutter width: in view mode the file's total; in
        // an edit session the live would-be total (original
        // + the buffer's delta), matching `build_rows` so
        // buffer rows and renumbered rows below share one
        // column (Step 1.5 live renumbering).
        let width = model::gutter_width(
            self.lines.len(),
            self.edit.as_ref().map_or(0, |e| e.delta()),
        );
        // Soft wrap: the buffer renders (and its cursor /
        // ↑↓ movement maps) against the terminal's current
        // width.
        let term_cols = self.edit_term_cols();
        if let Some(edit) = &mut self.edit {
            edit.set_layout(width, term_cols);
        }
        // Feed the buffer's version to the live provider:
        // a version it has not refreshed for marks it stale
        // and starts the debounce clock (see the event
        // loop's poll timeout).
        if let (Some(edit), Some(live)) = (self.edit.as_ref(), self.live.as_mut()) {
            live.observe_version(edit.version, Instant::now());
        }
        let edit_rows = self.edit.as_ref().map(|edit| {
            let provider = match &self.live {
                Some(live) => SpanProvider::live(live),
                None => SpanProvider::new(
                    self.highlights.as_ref(),
                    edit.start_line,
                    edit.orig_range.1 - edit.orig_range.0 + 1,
                ),
            };
            EditRows {
                path: edit.path.clone(),
                range: edit.orig_range,
                rows: edit.render_block(width, &provider, &edit_search),
                delta: edit.delta(),
            }
        });
        // The find overlay (view mode only: while editing,
        // matches render inside the buffer rows instead).
        // No overlay — the common, searchless case — keeps
        // the plain full build, byte-identical to before.
        let overlay_map = self.view_search_map();
        let overlay = overlay_map.as_ref().map(|map| model::SearchOverlay {
            by_line: map,
            reveal_line: self.compact_reveal_line(),
        });
        self.rows = match &overlay {
            Some(overlay) => model::visible_rows_search(
                &self.header,
                self.active_sections(),
                self.active_nodes(),
                &self.lines,
                &self.expanded,
                self.compact,
                self.highlights.as_ref(),
                edit_rows.as_ref(),
                Some(overlay),
            ),
            None => model::visible_rows_full(
                &self.header,
                self.active_sections(),
                self.active_nodes(),
                &self.lines,
                &self.expanded,
                self.compact,
                self.highlights.as_ref(),
                edit_rows.as_ref(),
            ),
        };
        if self.selected >= self.rows.len() {
            self.selected = self.rows.len().saturating_sub(1);
        }
        match &self.edit {
            Some(edit) => {
                // Selection and the terminal cursor follow
                // the buffer cursor's DISPLAY row: the first
                // row of its line (its first wrap segment),
                // plus the segment the cursor sits on.
                let (offset, col) = edit.cursor_display_pos(width);
                if let Some(block_start) = self
                    .rows
                    .iter()
                    .position(|r| matches!(r.kind, RowKind::Edit { .. }))
                {
                    self.selected = block_start + offset;
                }
                self.cursor_pos = Some((self.selected, col as u16));
            }
            None => self.cursor_pos = None,
        }
        self.clamp_scroll();
    }

    /// How long the event loop may block before a pending
    /// live re-highlight comes due (`None`: no refresh is
    /// pending, block indefinitely). Nonzero only while
    /// editing with unrefreshed edits — view mode and clean
    /// buffers never pay a poll timeout.
    pub fn rehighlight_wait(&self) -> Option<Duration> {
        let live_wait = self.live.as_ref().and_then(|live| live.wait(Instant::now()));
        // The find refresh rides the same debounce: while
        // edit matches are stale, the loop wakes for them
        // too (whichever wait is shorter wins).
        let find_wait = self.search.edit_stale_since.map(|since| {
            crate::edit::REHIGHLIGHT_DEBOUNCE.saturating_sub(since.elapsed())
        });
        match (live_wait, find_wait) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Run the debounced re-highlight, if one is due: the
    /// provider splices the buffer into the full line set
    /// and re-runs the whole-file highlight engine, then
    /// the rows rebuild on the fresh spans. Never called on
    /// a keystroke — keystrokes only mark the provider
    /// stale (via `rebuild`'s version observation).
    pub fn refresh_rehighlight_if_due(&mut self) {
        let due = self
            .live
            .as_ref()
            .is_some_and(|live| live.due(Instant::now()));
        if !due {
            return;
        }
        let Some((texts, version)) = self.edit.as_ref().map(|edit| {
            (
                edit.lines.iter().map(|l| l.text.clone()).collect::<Vec<String>>(),
                edit.version,
            )
        }) else {
            return;
        };
        if let Some(live) = &mut self.live {
            live.refresh(&texts, version);
        }
        self.rebuild();
        self.refresh_find_if_due();
    }

    /// The find half of the debounced refresh: buffer
    /// edits leave the edit-scope matches stale (marked
    /// in `rebuild`); once the same 125 ms debounce has
    /// elapsed, recompute them against the live buffer.
    /// The current match is clamped to the same position
    /// when it survives — the cursor and selection are
    /// NOT moved (the user may be mid-edit elsewhere in
    /// the buffer; the next cycle keypress re-selects).
    fn refresh_find_if_due(&mut self) {
        let due = self
            .search
            .edit_stale_since
            .is_some_and(|t| t.elapsed() >= crate::edit::REHIGHLIGHT_DEBOUNCE);
        if !due {
            return;
        }
        self.search.edit_stale_since = None;
        if self.edit.is_none() || self.search.query.is_empty() {
            self.search.edit_matches.clear();
            self.search.edit_current = None;
            return;
        }
        let old = self
            .search
            .edit_current
            .and_then(|i| self.search.edit_matches.get(i).copied());
        self.search.edit_matches = self.compute_edit_matches();
        self.search.edit_current = crate::find::clamp_current(&self.search.edit_matches, old);
        if let Some(edit) = &self.edit {
            self.search.edit_version = edit.version;
        }
        self.rebuild();
    }

    // ------------------------------------------------
    // Find (see `crate::find` for the matching engine).
    // Two scopes: the whole file in view mode, the edit
    // buffer in edit mode. The search bar owns the keys
    // while it is open; in view mode `n`/`N` keep cycling
    // after it closes with Esc (the ✕ button is the only
    // close that clears the search).
    // ------------------------------------------------

    /// Mark the edit-scope matches stale when the buffer
    /// has moved past the version they were computed
    /// from; `refresh_find_if_due` recomputes them on
    /// the re-highlight debounce.
    fn note_find_staleness(&mut self) {
        if self.search.query.is_empty() {
            return;
        }
        if let Some(edit) = &self.edit {
            if edit.version != self.search.edit_version
                && self.search.edit_stale_since.is_none()
            {
                self.search.edit_stale_since = Some(Instant::now());
            }
        }
    }

    /// The edit-scope overlay for `EditState::render_block`:
    /// one (start, end, is-current) list per buffer line.
    fn edit_search_lines(&self) -> Vec<Vec<(usize, usize, bool)>> {
        let Some(edit) = &self.edit else {
            return Vec::new();
        };
        let mut out: Vec<Vec<(usize, usize, bool)>> =
            (0..edit.lines.len()).map(|_| Vec::new()).collect();
        for (i, m) in self.search.edit_matches.iter().enumerate() {
            if let Some(slot) = out.get_mut(m.line) {
                slot.push((m.start, m.end, Some(i) == self.search.edit_current));
            }
        }
        out
    }

    /// The view-scope overlay map (1-based line → raw
    /// ranges), or None when there is nothing to overlay:
    /// no query, or an edit session is up (the buffer
    /// scope owns highlighting then).
    fn view_search_map(&self) -> Option<HashMap<usize, Vec<(usize, usize, bool)>>> {
        if self.edit.is_some() || self.search.query.is_empty() {
            return None;
        }
        let mut map: HashMap<usize, Vec<(usize, usize, bool)>> = HashMap::new();
        for (i, m) in self.search.matches.iter().enumerate() {
            map.entry(m.line + 1)
                .or_default()
                .push((m.start, m.end, Some(i) == self.search.current));
        }
        Some(map)
    }

    /// The compact reveal exception: in compact mode the
    /// current match's line renders despite compact when
    /// it is a root gap line (no top-level section of the
    /// active tree covers it).
    fn compact_reveal_line(&self) -> Option<usize> {
        if !self.compact || self.edit.is_some() {
            return None;
        }
        let cur = self.search.current?;
        let line_no = self.search.matches.get(cur)?.line + 1;
        let covered = self.active_nodes().iter().any(|node| {
            let s = model::section_at(self.active_sections(), &node.head);
            s.start_line <= line_no && line_no <= s.end_line
        });
        if covered {
            None
        } else {
            Some(line_no)
        }
    }

    fn compute_view_matches(&self) -> Vec<crate::find::Match> {
        let texts: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        crate::find::find_all(&texts, &self.search.query)
    }

    fn compute_edit_matches(&self) -> Vec<crate::find::Match> {
        let Some(edit) = &self.edit else {
            return Vec::new();
        };
        let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
        crate::find::find_all(&texts, &self.search.query)
    }

    /// Recompute the view scope; the current match
    /// becomes the first at or after `anchor`.
    fn recompute_view_matches(&mut self, anchor: (usize, usize)) {
        self.search.matches = self.compute_view_matches();
        self.search.current =
            crate::find::at_or_after(&self.search.matches, anchor.0, anchor.1);
    }

    /// Recompute the edit scope (and stamp the buffer
    /// version it was computed from).
    fn recompute_edit_matches(&mut self, anchor: (usize, usize)) {
        self.search.edit_matches = self.compute_edit_matches();
        self.search.edit_current =
            crate::find::at_or_after(&self.search.edit_matches, anchor.0, anchor.1);
        if let Some(edit) = &self.edit {
            self.search.edit_version = edit.version;
        }
        self.search.edit_stale_since = None;
    }

    /// The 1-based source line the current selection sits
    /// on (the view-mode anchor when the bar opens).
    fn selected_line(&self) -> usize {
        match &self.rows[self.selected].kind {
            RowKind::Body { line_no, .. } | RowKind::RootLine { line_no } => *line_no,
            RowKind::Section { head, .. } => {
                model::section_at(self.active_sections(), head).start_line
            }
            RowKind::Edit { index } => {
                self.edit.as_ref().map_or(1, |e| e.start_line + index)
            }
            RowKind::FileHeader => 1,
        }
    }

    /// The chain of section paths (outermost first) of
    /// the active tree containing `line_no` — the match's
    /// owner chain. Empty for a root gap line.
    fn containing_chain(&self, line_no: usize) -> Vec<Path> {
        let sections = self.active_sections();
        let mut chain = Vec::new();
        let mut level: &[Node] = self.active_nodes();
        loop {
            let Some(node) = level.iter().find(|n| {
                let s = model::section_at(sections, &n.head);
                s.start_line <= line_no && line_no <= s.end_line
            }) else {
                break;
            };
            chain.push(node.head.clone());
            level = &node.children;
        }
        chain
    }

    /// Jump to view-scope match `idx`: expand its whole
    /// owner chain (ancestors AND the containing section
    /// itself), rebuild, land the selection on the
    /// match's line — its body/root row when one renders,
    /// else the containing section's header row — and
    /// scroll it into view.
    fn goto_match(&mut self, idx: usize) {
        let Some(m) = self.search.matches.get(idx).copied() else {
            return;
        };
        self.search.current = Some(idx);
        let line_no = m.line + 1;
        let chain = self.containing_chain(line_no);
        for head in &chain {
            self.expanded.insert(head.clone());
        }
        self.rebuild();
        let on_line = self.rows.iter().position(|r| match &r.kind {
            RowKind::Body { line_no: n, .. } | RowKind::RootLine { line_no: n } => {
                *n == line_no
            }
            _ => false,
        });
        let target = on_line.or_else(|| {
            chain.last().and_then(|head| {
                self.rows.iter().position(|r| {
                    matches!(&r.kind, RowKind::Section { head: h, .. } if h == head)
                })
            })
        });
        if let Some(i) = target {
            self.selected = i;
        }
        self.ensure_selected_visible();
    }

    /// Move the edit cursor onto edit-scope match `idx`
    /// and select the matched span, so typing replaces
    /// it (the editor's ordinary selection machinery).
    fn select_edit_match(&mut self, idx: usize) {
        let Some(m) = self.search.edit_matches.get(idx).copied() else {
            return;
        };
        self.search.edit_current = Some(idx);
        if let Some(edit) = &mut self.edit {
            edit.mouse_extend((m.line, m.start), (m.line, m.end));
        }
    }

    /// Cycle the active scope by `dir` (+1 / −1),
    /// wrapping around. With the bar closed in view mode
    /// each jump announces `find: k/N` on the status line
    /// (the house style); with no matches it announces
    /// `find: no matches` instead.
    fn cycle_match(&mut self, dir: isize) {
        if self.search.query.is_empty() {
            return;
        }
        if self.edit.is_some() {
            let n = self.search.edit_matches.len();
            if n == 0 {
                return;
            }
            let next = match self.search.edit_current {
                Some(c) => (c as isize + dir).rem_euclid(n as isize) as usize,
                None => {
                    if dir > 0 {
                        0
                    } else {
                        n - 1
                    }
                }
            };
            self.select_edit_match(next);
            self.rebuild();
            self.ensure_selected_visible();
            return;
        }
        let n = self.search.matches.len();
        if n == 0 {
            if !self.search.bar_open {
                self.status = Some("find: no matches".to_string());
            }
            return;
        }
        let next = match self.search.current {
            Some(c) => (c as isize + dir).rem_euclid(n as isize) as usize,
            None => {
                if dir > 0 {
                    0
                } else {
                    n - 1
                }
            }
        };
        self.goto_match(next);
        if !self.search.bar_open {
            self.status = Some(format!("find: {}", self.search.counter(false)));
        }
    }

    /// Open the search bar. The anchor is the current
    /// match when a search is already live (continuity),
    /// else the position the bar opens from (the selected
    /// row's line in view mode, the edit cursor in edit
    /// mode); a live query recomputes from the anchor and
    /// jumps, exactly as if it had just been typed.
    fn open_find_bar(&mut self) {
        self.edit_drag = None;
        if self.edit.is_some() {
            self.search.anchor = self
                .search
                .edit_current
                .and_then(|i| self.search.edit_matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or_else(|| {
                    self.edit
                        .as_ref()
                        .map_or((0, 0), |e| (e.cursor_line, e.cursor_col))
                });
            if !self.search.query.is_empty() {
                let anchor = self.search.anchor;
                self.recompute_edit_matches(anchor);
                if let Some(cur) = self.search.edit_current {
                    self.select_edit_match(cur);
                }
            }
        } else {
            self.search.anchor = self
                .search
                .current
                .and_then(|i| self.search.matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or_else(|| (self.selected_line().saturating_sub(1), 0));
            if !self.search.query.is_empty() {
                let anchor = self.search.anchor;
                self.recompute_view_matches(anchor);
                if let Some(cur) = self.search.current {
                    self.goto_match(cur);
                }
            }
        }
        self.search.bar_open = true;
        self.search.bar_cursor = self.search.query.chars().count();
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Close the search bar. `clear` is the ✕ button:
    /// the search goes away entirely. A plain close (Esc)
    /// keeps a view-mode search live for `n`/`N` and
    /// announces where it stands; in edit mode the cursor
    /// simply stays on the current match.
    fn close_find_bar(&mut self, clear: bool) {
        if clear {
            self.search.clear();
        } else {
            self.search.bar_open = false;
            if self.edit.is_none() && !self.search.query.is_empty() {
                self.status = Some(format!("find: {}", self.search.counter(false)));
            }
        }
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// After the file's lines were re-adopted (a save):
    /// recompute both find scopes against the new state —
    /// the view scope clamped to the old current match's
    /// position, the edit scope (when a fresh buffer
    /// continues the session) re-anchored at its cursor.
    fn recompute_search_after_adoption(&mut self) {
        if self.search.query.is_empty() {
            return;
        }
        let old = self
            .search
            .current
            .and_then(|i| self.search.matches.get(i).copied());
        self.search.matches = self.compute_view_matches();
        self.search.current = crate::find::clamp_current(&self.search.matches, old);
        let edit_anchor = self
            .edit
            .as_ref()
            .map(|e| (e.cursor_line, e.cursor_col, e.version));
        match edit_anchor {
            Some((line, col, version)) => {
                self.search.edit_matches = self.compute_edit_matches();
                self.search.edit_current =
                    crate::find::at_or_after(&self.search.edit_matches, line, col);
                self.search.edit_version = version;
            }
            None => {
                self.search.edit_matches.clear();
                self.search.edit_current = None;
            }
        }
        self.search.edit_stale_since = None;
    }

    /// A query edit (typing, deletion, paste): recompute
    /// the active scope from the anchor — the current
    /// match's position when one is live, so editing the
    /// query keeps the reader where they are — and jump
    /// to the first match at or after it.
    fn search_query_changed(&mut self) {
        if self.edit.is_some() {
            let anchor = self
                .search
                .edit_current
                .and_then(|i| self.search.edit_matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or(self.search.anchor);
            self.recompute_edit_matches(anchor);
            if let Some(cur) = self.search.edit_current {
                self.select_edit_match(cur);
            }
        } else {
            let anchor = self
                .search
                .current
                .and_then(|i| self.search.matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or(self.search.anchor);
            self.recompute_view_matches(anchor);
            if let Some(cur) = self.search.current {
                self.goto_match(cur);
            }
        }
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Insert one character into the query at the bar
    /// cursor (char indices throughout, like the editor).
    fn bar_insert(&mut self, c: char) {
        let chars: Vec<char> = self.search.query.chars().collect();
        let at = self.search.bar_cursor.min(chars.len());
        let mut next: Vec<char> = chars[..at].to_vec();
        next.push(c);
        next.extend_from_slice(&chars[at..]);
        self.search.query = next.into_iter().collect();
        self.search.bar_cursor = at + 1;
    }

    /// Delete from the query: `dir` −1 is Backspace (the
    /// char before the cursor), +1 is Delete (the char at
    /// it). True when the query changed.
    fn bar_delete(&mut self, dir: isize) -> bool {
        let chars: Vec<char> = self.search.query.chars().collect();
        let cursor = self.search.bar_cursor.min(chars.len());
        let at = if dir < 0 {
            if cursor == 0 {
                return false;
            }
            cursor - 1
        } else {
            if cursor >= chars.len() {
                return false;
            }
            cursor
        };
        let mut next: Vec<char> = chars[..at].to_vec();
        next.extend_from_slice(&chars[at + 1..]);
        self.search.query = next.into_iter().collect();
        self.search.bar_cursor = at;
        true
    }

    /// The bar owns the keys while it is open: printable
    /// characters edit the query, the editing keys move
    /// within it, ↑/↓ and Enter/Shift+Enter cycle, Esc
    /// closes (keeping a view-mode search). Everything
    /// else is inert.
    fn handle_bar_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => self.close_find_bar(false),
            KeyCode::Enter => self.cycle_match(if shift { -1 } else { 1 }),
            KeyCode::Down => self.cycle_match(1),
            KeyCode::Up => self.cycle_match(-1),
            KeyCode::Backspace => {
                if self.bar_delete(-1) {
                    self.search_query_changed();
                }
            }
            KeyCode::Delete => {
                if self.bar_delete(1) {
                    self.search_query_changed();
                }
            }
            KeyCode::Left => {
                self.search.bar_cursor = self.search.bar_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let n = self.search.query.chars().count();
                self.search.bar_cursor = (self.search.bar_cursor + 1).min(n);
            }
            KeyCode::Home => self.search.bar_cursor = 0,
            KeyCode::End => {
                self.search.bar_cursor = self.search.query.chars().count();
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.bar_insert(c);
                self.search_query_changed();
            }
            _ => {}
        }
        false
    }

    /// The search bar's layout at `width` cells: the
    /// `find:` label, the query (windowed around the text
    /// cursor when it overflows, with `…` clips), the
    /// counter, and the ▲ ▼ ✕ buttons. One pure layout
    /// shared by the draw and the mouse hit test, so the
    /// buttons' hit regions are exactly what renders.
    fn bar_layout(&self, width: usize) -> BarLayout {
        let ui = self.theme.ui();
        let badge_style = Style::default().fg(Color::Black).bg(ui.accent);
        let label_style = Style::default().fg(ui.accent).add_modifier(Modifier::BOLD);
        let counter = self.search.counter(self.edit.is_some());
        let badges: [(BarButton, &str); 3] = [
            (BarButton::Prev, "▲"),
            (BarButton::Next, "▼"),
            (BarButton::Close, "✕"),
        ];
        let badge_text = |glyph: &str| format!(" {glyph} ");
        let badges_w: usize =
            badges.iter().map(|(_, g)| badge_text(g).width()).sum::<usize>()
                + (badges.len() - 1);
        let counter_part = if counter.is_empty() {
            String::new()
        } else {
            format!("{counter}  ")
        };
        let label = "find: ";
        // One cell always separates the query from what
        // follows it (the counter, or the buttons).
        let avail = width
            .saturating_sub(label.width() + counter_part.width() + badges_w + 1);
        let chars: Vec<char> = self.search.query.chars().collect();
        let widths: Vec<usize> = chars
            .iter()
            .map(|c| UnicodeWidthChar::width(*c).unwrap_or(0))
            .collect();
        let total: usize = widths.iter().sum();
        let cursor = self.search.bar_cursor.min(chars.len());
        let (ws, we) = if total <= avail {
            (0, chars.len())
        } else {
            // Window around the cursor, grown outward;
            // two cells stay reserved for the `…` clips.
            let budget = avail.saturating_sub(2);
            let (mut ws, mut we) = (cursor, cursor);
            let mut used = 0usize;
            loop {
                let mut grew = false;
                if ws > 0 && used + widths[ws - 1] <= budget {
                    ws -= 1;
                    used += widths[ws];
                    grew = true;
                }
                if we < chars.len() && used + widths[we] <= budget {
                    used += widths[we];
                    we += 1;
                    grew = true;
                }
                if !grew {
                    break;
                }
            }
            (ws, we)
        };
        let mut spans: Vec<Span> = Vec::new();
        let mut col = 0usize;
        spans.push(Span::styled(label.to_string(), label_style));
        col += label.width();
        if ws > 0 {
            spans.push(Span::raw("…"));
            col += 1;
        }
        let cursor_col = col + widths[ws..cursor.min(we)].iter().sum::<usize>();
        spans.push(Span::raw(chars[ws..we].iter().collect::<String>()));
        col += widths[ws..we].iter().sum::<usize>();
        if we < chars.len() {
            spans.push(Span::raw("…"));
            col += 1;
        }
        if counter_part.is_empty() {
            spans.push(Span::raw(" "));
            col += 1;
        } else {
            col += counter_part.width();
            spans.push(Span::styled(
                counter_part,
                Style::default().fg(Color::DarkGray),
            ));
        }
        let mut hits = Vec::new();
        for (i, (button, glyph)) in badges.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
                col += 1;
            }
            let text = badge_text(glyph);
            let w = text.width();
            hits.push((*button, col, col + w));
            spans.push(Span::styled(text, badge_style));
            col += w;
        }
        BarLayout {
            line: Line::from(spans),
            cursor_col: (cursor_col < width).then_some(cursor_col),
            hits,
        }
    }

    /// The bar button under a terminal cell, if any (the
    /// bar is the first row inside the frame).
    fn bar_button_at(&self, column: u16, row: u16) -> Option<BarButton> {
        if !self.search.bar_open {
            return None;
        }
        let inset = if self.framed() { 1u16 } else { 0 };
        if row != self.area.y + inset {
            return None;
        }
        let width = self.area.width.saturating_sub(inset * 2) as usize;
        let layout = self.bar_layout(width);
        let col = (column as usize).checked_sub((self.area.x + inset) as usize)?;
        layout
            .hits
            .iter()
            .find(|(_, s, e)| col >= *s && col < *e)
            .map(|(b, _, _)| *b)
    }

    fn max_scroll(&self) -> usize {
        // The largest scroll whose rendered window still
        // starts within the rows: the content height is the
        // number of rows a frame can show, so beyond
        // `rows - content_height` the window would run past
        // the last row. (Framed at scroll 0/1 the first
        // rendered index is 1 either way; the max is still
        // expressed in scroll units.)
        self.rows.len().saturating_sub(self.content_height())
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.scroll > max {
            self.scroll = max;
        }
    }

    fn ensure_selected_visible(&mut self) {
        let h = self.content_height();
        let first = self.first_rendered_index();
        if self.selected < first {
            // Framed with the header selected (index 0):
            // the header is the border title, always
            // "visible" — scroll 0 is the right answer.
            self.scroll = if self.framed() && self.selected == 0 {
                0
            } else {
                self.selected
            };
        } else if self.selected >= first + h {
            self.scroll = self.selected + 1 - h;
        }
        self.clamp_scroll();
    }

    /// Move the selection by `delta` selectable rows (the file
    /// header row is not selectable).
    fn move_selection(&mut self, delta: isize) {
        if self.rows.len() <= 1 {
            return;
        }
        let mut idx = self.selected as isize;
        let step = delta.signum();
        for _ in 0..delta.abs() {
            let mut next = idx + step;
            while next > 0 && next < self.rows.len() as isize
                && matches!(self.rows[next as usize].kind, RowKind::FileHeader)
            {
                next += step;
            }
            if next < 1 || next >= self.rows.len() as isize {
                break;
            }
            idx = next;
        }
        self.selected = idx as usize;
        self.ensure_selected_visible();
    }

    fn select_first(&mut self) {
        if self.rows.len() > 1 {
            self.selected = 1;
            self.ensure_selected_visible();
        }
    }

    fn select_last(&mut self) {
        if !self.rows.is_empty() {
            self.selected = self.rows.len() - 1;
            self.ensure_selected_visible();
        }
    }

    fn page(&mut self, dir: isize) {
        let h = self.content_height() as isize;
        self.move_selection(dir * h);
    }

    fn toggle(&mut self, head: &Path) {
        if !self.expanded.remove(head) {
            self.expanded.insert(head.clone());
        }
        self.rebuild();
    }

    /// `c`: flip compact mode (root line rows shown or
    /// omitted). The selection stays on the same logical row
    /// where possible — the same anchor-and-relocate the
    /// fold rebuilds use; when the selected row itself is a
    /// root line row that compact mode removes, the selection
    /// stays at its (clamped) index. The toggle names itself
    /// in the status line (`compact: on` / `compact: off`),
    /// through the ordinary status mechanism: without it, on
    /// a file with no root line rows the keypress changes
    /// nothing visible and reads as a dead key.
    /// Adopt the theme set's active preset as the rendered
    /// theme: `theme`, `theme_invalid` and the header badge
    /// move together. Called after the active preset or
    /// the Custom slot changes (a `t` cycle, a live
    /// reload); the caller rebuilds.
    fn sync_theme_from_set(&mut self) {
        self.theme = self.theme_set.active_theme();
        self.theme_invalid = self.theme_set.active_invalid();
        self.refresh_header();
    }

    /// Attach the persisted viewer state (see
    /// `crate::state`): apply the stored choices over the
    /// startup ones and arm write-through persistence to
    /// `path`. `main` calls this for interactive runs
    /// only, after construction — `--dump` runs never
    /// reach it, so their output stays purely a function
    /// of their flags.
    ///
    /// Precedence: a stored preset wins when it is
    /// usable (a stored `Custom` with no theme file this
    /// run falls back to the startup selection — see
    /// `ThemeSet::try_set_active`); the stored compact
    /// value applies unless `compact_flag` (an explicit
    /// `--compact`) was passed, which overrides it for
    /// this run — and a flag that displaces a stored
    /// `false` persists the effective pair at once, like
    /// any other change. Attaching alone writes nothing:
    /// a run that changes nothing leaves no state file.
    pub fn attach_state(
        &mut self,
        path: Option<PathBuf>,
        stored: PersistedState,
        compact_flag: bool,
    ) {
        self.state_path = path;
        // The triple the file is known to hold — only a
        // fully-stated file pins it; a partial file means
        // the next change writes the whole effective
        // triple.
        self.state_known = match (stored.preset, stored.compact, stored.comments) {
            (Some(preset), Some(compact), Some(comments)) => Some((preset, compact, comments)),
            _ => None,
        };
        // The AI slice the file holds, as parsed: the
        // panel's choices start from it, and it pins
        // what the next write must actually change.
        self.state_ai = stored.ai.clone();
        self.state_ai_known = Some(stored.ai);
        if let Some(preset) = stored.preset {
            let before = self.theme_set.active();
            if self.theme_set.try_set_active(preset) && self.theme_set.active() != before {
                self.sync_theme_from_set();
                self.rebuild();
                self.ensure_selected_visible();
            }
        }
        if !compact_flag {
            if let Some(stored_compact) = stored.compact {
                if stored_compact != self.compact {
                    self.compact = stored_compact;
                    self.rebuild();
                    self.ensure_selected_visible();
                }
            }
        }
        // A stored comments choice applies only when this
        // file can honour it: the extraction must support
        // the language and find at least as many sections
        // as the `m` gate asks for. When it cannot, the
        // run starts in structure view and the state file
        // is left exactly as it was — the stored choice is
        // not rewritten away (the known triple above keeps
        // it), so the preference revives on a file where
        // it applies, exactly as a stored `Custom` preset
        // revives when its theme file returns.
        if stored.comments == Some(true) {
            self.ensure_comments();
            let applicable = self.comments.as_ref().is_some_and(|data| {
                data.stats.supported && data.stats.section_candidate_count >= 3
            });
            if applicable {
                self.set_view(ViewKind::Comments);
            }
        }
        if compact_flag && stored.compact == Some(false) {
            self.persist_state();
        }
    }

    /// Write the effective `(preset, compact, comments)`
    /// triple to the state file — when this run persists
    /// (see `attach_state`) and the triple actually moved
    /// since the file's known contents. Best-effort by
    /// construction (see `crate::state`): a failed write
    /// is swallowed and the triple still counts as known,
    /// so a broken state path costs at most one attempt
    /// per change, never a retry loop or a message.
    fn persist_state(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let triple = (
            self.theme_set.active(),
            self.compact,
            self.view == ViewKind::Comments,
        );
        if self.state_known == Some(triple)
            && self.state_ai_known.as_ref() == Some(&self.state_ai)
        {
            return;
        }
        crate::state::save_full(&path, triple.0, triple.1, triple.2, &self.state_ai);
        self.state_known = Some(triple);
        self.state_ai_known = Some(self.state_ai.clone());
    }

    /// The `t` key (view mode): cycle the theme preset —
    /// the look swaps and redraws immediately — and name
    /// the preset landed on in the status line, through
    /// the ordinary status mechanism (the next real status
    /// message replaces it). In edit mode `t` never
    /// reaches here: it types the letter (see
    /// `handle_edit_key`).
    fn cycle_theme(&mut self) {
        let preset = self.theme_set.cycle_next();
        self.status = Some(format!("theme: {}", preset.name()));
        self.sync_theme_from_set();
        self.rebuild();
        self.ensure_selected_visible();
        self.persist_state();
    }

    /// How long the event loop may block before it must
    /// wake anyway: the sooner of the re-highlight
    /// debounce deadline and the theme-file poll tick.
    /// The loop therefore wakes at least every
    /// `THEME_POLL_TICK` even when idle — the cost is one
    /// stat per tick plus a no-diff redraw.
    pub fn poll_wait(&self) -> Duration {
        const THEME_POLL_TICK: Duration = Duration::from_millis(500);
        // While an AI request streams, wake often enough
        // that tokens render as they land.
        if self.ai.streaming() {
            return Duration::from_millis(50);
        }
        match self.rehighlight_wait() {
            Some(wait) => wait.min(THEME_POLL_TICK),
            None => THEME_POLL_TICK,
        }
    }

    /// One live-reload poll of the theme file (called by
    /// the event loop on each poll timeout): stat the
    /// file, and when its signature moved, re-resolve it
    /// into the Custom slot. On `Custom` a change applies
    /// immediately (an invalid edit keeps the last good
    /// look and raises the badge; a deletion keeps the
    /// look and clears the badge); on a built-in preset
    /// the slot updates silently, so cycling to `Custom`
    /// lands on the fresh file. A file appearing where
    /// none existed joins the cycle from then on.
    pub fn poll_theme_file(&mut self) {
        let Some(path) = self.theme_path.clone() else {
            return;
        };
        let sig = file_signature(&path);
        if sig == self.theme_sig {
            return;
        }
        self.theme_sig = sig;
        let changed = match sig {
            None => self.theme_set.note_custom_deleted(),
            Some(_) => {
                let loaded = crate::theme::load_from_path(&path);
                self.theme_set.note_custom_reloaded(&loaded)
            }
        };
        if changed && self.theme_set.active() == PresetId::Custom {
            self.sync_theme_from_set();
            self.rebuild();
        }
    }

    /// Compute (once per file load) and cache the
    /// comments view's data: Module B's extraction over
    /// the model's normalized lines — joining them
    /// reproduces the file's line coordinates exactly,
    /// since the extractor normalizes with the same
    /// splitter — plus Module C's statistics over it.
    fn ensure_comments(&mut self) {
        if self.comments.is_some() {
            return;
        }
        let content = self.lines.join("\n");
        let input = rrg::extract::SourceInput::new(&content)
            .with_language(&self.outline.lang)
            .with_path(std::path::Path::new(&self.path));
        let extraction = rrg::extract::extract_comments(input);
        self.comments = Some(crate::comments::build(&extraction, &self.outline.sections));
    }

    /// Switch the on-screen view, swapping the fold state
    /// with the parked set so each view keeps its own
    /// folds. The header gains/loses its `[comments]`
    /// badge via `refresh_header`.
    fn set_view(&mut self, view: ViewKind) {
        if self.view == view {
            return;
        }
        self.view = view;
        std::mem::swap(&mut self.expanded, &mut self.parked_expanded);
        self.refresh_header();
        self.rebuild();
        self.ensure_selected_visible();
        // Find: the query survives a view switch — the
        // matches are line-based and unchanged, but their
        // section mapping belongs to the new tree, so the
        // current match is re-landed (expanded into view)
        // there.
        if self.edit.is_none() {
            if let Some(cur) = self.search.current {
                self.goto_match(cur);
            }
        }
    }

    /// The `m` key (view mode): toggle the comments view,
    /// gated by Module C's statistics — the gate Jojo
    /// settled: the section *count* decides (it is the
    /// number of rows the view would show), the comment
    /// *percentage* only explains, in the status line.
    ///
    /// * no comment profile for the file's language →
    ///   a notice, no switch;
    /// * fewer than 3 candidate sections → a notice
    ///   naming the counts, no switch — but the refusal
    ///   arms a force flag, and a second `m` press (with
    ///   no other key in between) switches anyway: an
    ///   explicit second press outranks the heuristic;
    /// * otherwise the view switches, and the status
    ///   reports the counts it switched on.
    ///
    /// In comments view, `m` switches back (`comments:
    /// off`). Every effective switch persists (see
    /// `persist_state`); a refusal does not.
    fn toggle_comments(&mut self) {
        if self.view == ViewKind::Comments {
            self.comments_force = false;
            self.set_view(ViewKind::Structure);
            self.status = Some("comments: off".to_string());
            self.persist_state();
            return;
        }
        self.ensure_comments();
        let (supported, count, percentage) = match &self.comments {
            Some(data) => (
                data.stats.supported,
                data.stats.section_candidate_count,
                data.stats.comment_percentage,
            ),
            None => (false, 0, 0.0),
        };
        if !supported {
            self.status = Some(format!(
                "comments: no comment profile for {}",
                self.outline.lang
            ));
            return;
        }
        let percent = (percentage * 100.0).round() as i64;
        let noun = if count == 1 { "section" } else { "sections" };
        if count < 3 && !self.comments_force {
            self.comments_force = true;
            self.status = Some(format!(
                "comments: only {count} {noun} ({percent}% of lines) — not much to show · press m again to show anyway"
            ));
            return;
        }
        self.comments_force = false;
        self.set_view(ViewKind::Comments);
        self.status = Some(format!("comments: {count} {noun} · {percent}% of lines"));
        self.persist_state();
    }

    fn toggle_compact(&mut self) {
        let anchor = self.rows[self.selected].kind.clone();
        self.compact = !self.compact;
        self.status = Some(if self.compact {
            "compact: on".to_string()
        } else {
            "compact: off".to_string()
        });
        self.rebuild();
        if let Some(i) = self.rows.iter().position(|r| r.kind == anchor) {
            self.selected = i;
        }
        self.ensure_selected_visible();
        self.persist_state();
    }

    fn expand_selected(&mut self) {
        if let RowKind::Section { head, .. } = &self.rows[self.selected].kind {
            let head = head.clone();
            if self.expanded.insert(head) {
                self.rebuild();
            }
        }
    }

    /// `→`: reveal one deeper level of the section the
    /// selected row belongs to. On a collapsed section title
    /// this is the plain expand (the same as Enter); on an
    /// expanded title or a body line it expands all of that
    /// section's currently-collapsed *direct* children,
    /// revealing the next depth level inside it. A section
    /// with no collapsed direct children (a leaf, or all
    /// children already expanded) is a no-op — one press
    /// never expands more than one level. The selection
    /// stays on the same row.
    fn expand_deeper(&mut self) {
        let target: Path = match &self.rows[self.selected].kind {
            RowKind::Section { head, .. } => {
                if !self.expanded.contains(head) {
                    // Collapsed title: expand the section
                    // itself, exactly as before.
                    self.expand_selected();
                    return;
                }
                head.clone()
            }
            // A body line's section is the section that
            // directly owns the line.
            RowKind::Body { owner, .. } => owner.clone(),
            // A root line row has no owner section: → is a no-op.
            RowKind::RootLine { .. } => return,
            RowKind::FileHeader => return,
            // Edit rows only exist in edit mode, where the
            // fold keys never reach here.
            RowKind::Edit { .. } => return,
        };
        let Some(node) = find_node(self.active_nodes(), &target) else {
            return;
        };
        let child_heads: Vec<Path> = node.children.iter().map(|c| c.head.clone()).collect();
        // Expanding the children inserts rows below them,
        // which can shift the selected row's index (a body
        // line below a child section, say): remember the row
        // itself and re-locate it after the rebuild.
        let anchor = self.rows[self.selected].kind.clone();
        let mut changed = false;
        for h in child_heads {
            changed |= self.expanded.insert(h);
        }
        if changed {
            self.rebuild();
            if let Some(i) = self.rows.iter().position(|r| r.kind == anchor) {
                self.selected = i;
            }
            self.ensure_selected_visible();
        }
    }

    fn collapse_selected(&mut self) {
        match &self.rows[self.selected].kind {
            RowKind::Section { head, depth } => {
                let head = head.clone();
                let depth = *depth;
                if self.expanded.remove(&head) {
                    self.rebuild();
                    return;
                }
                // Already collapsed: collapse the nearest expanded
                // ancestor and select its header row.
                if depth > 1 {
                    for i in (0..self.selected).rev() {
                        if let RowKind::Section {
                            head: h,
                            depth: d,
                        } = &self.rows[i].kind
                        {
                            if *d < depth {
                                let h = h.clone();
                                if self.expanded.remove(&h) {
                                    self.rebuild();
                                    self.selected = i;
                                    self.ensure_selected_visible();
                                }
                                return;
                            }
                        }
                    }
                }
            }
            RowKind::Body { owner, .. } => {
                // Collapse the owning section and select its
                // header row.
                let owner = owner.clone();
                if self.expanded.remove(&owner) {
                    self.rebuild();
                    if let Some(i) = self.rows.iter().position(
                        |r| matches!(&r.kind, RowKind::Section { head, .. } if *head == owner),
                    ) {
                        self.selected = i;
                        self.ensure_selected_visible();
                    }
                }
            }
            // A root line row has no owner section: ← is a no-op.
            RowKind::RootLine { .. } => {}
            RowKind::FileHeader => {}
            RowKind::Edit { .. } => {}
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.max_scroll() as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
    }

    /// The edit buffer's 1-based inclusive range for a
    /// section: its own range plus its trailing blank gap —
    /// blank lines after `end_line`, up to (not including)
    /// the next section's start anywhere in the tree. The
    /// gap before the first section stays unowned. Shared
    /// by edit entry and the save path, so a section's
    /// buffer range is computed exactly one way.
    fn edit_range(&self, section: &rrg::model::Section) -> (usize, usize) {
        let mut start_lines = std::collections::HashSet::new();
        let mut stack: Vec<&rrg::model::Section> = self.outline.sections.iter().collect();
        while let Some(s) = stack.pop() {
            start_lines.insert(s.start_line);
            stack.extend(s.children.iter());
        }
        let mut gap_end = section.end_line;
        while gap_end < self.lines.len()
            && rrg::rules::is_blank(&self.lines[gap_end])
            && !start_lines.contains(&(gap_end + 1))
        {
            gap_end += 1;
        }
        (section.start_line, gap_end)
    }

    /// Build a fresh edit state over `section` (range from
    /// `edit_range`, lines and endings from the raw facts,
    /// cursor on buffer line `cursor_line`). `None` when
    /// the view has no file backing.
    fn make_edit_state(
        &self,
        path: Path,
        section: &rrg::model::Section,
        depth: usize,
        cursor_line: usize,
    ) -> Option<EditState> {
        let raw = self.raw.as_ref()?;
        let (start_line, gap_end) = self.edit_range(section);
        let lines: Vec<BufLine> = raw.lines[start_line - 1..gap_end]
            .iter()
            .map(|l| BufLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();
        let dominant = raw.dominant_ending();
        let above_ending = if start_line > 1 {
            Some(raw.lines[start_line - 2].ending)
        } else {
            None
        };
        Some(EditState::new(
            path,
            start_line,
            (start_line, gap_end),
            lines,
            cursor_line,
            0,
            depth,
            dominant,
            above_ending,
        ))
    }

    /// Drop expanded paths that no longer resolve in the
    /// current tree (after a save / reload re-parse).
    fn prune_expanded(&mut self) {
        // The active tree's head paths as an owned set, so
        // the retain below needs no borrow of the tree.
        let mut valid: HashSet<Path> = HashSet::new();
        let mut stack: Vec<&Node> = self.active_nodes().iter().collect();
        while let Some(node) = stack.pop() {
            valid.insert(node.head.clone());
            stack.extend(node.children.iter());
        }
        self.expanded.retain(|p| valid.contains(p));
    }

    /// Enter (view mode): open the selected row's section
    /// for editing in place. Resolution: a section title →
    /// that section (cursor at its start); a body line → its
    /// owner section, cursor on that line; a root gap line →
    /// the top-level section above the gap (trailing
    /// ownership), cursor on the gap line; the file-start
    /// gap and the file header do nothing.
    fn enter_edit(&mut self) {
        // The comments view is view-only in this step: its
        // sections are synthetic (no edit-range machinery
        // keys on them), so Enter refuses with a notice
        // instead of entering a buffer it cannot save.
        if self.view == ViewKind::Comments {
            self.status = Some("editing isn't available in comments view yet".to_string());
            return;
        }
        let (path, entry_line): (Path, Option<usize>) = match &self.rows[self.selected].kind {
            RowKind::Section { head, .. } => (head.clone(), None),
            RowKind::Body { owner, line_no } => (owner.clone(), Some(*line_no)),
            RowKind::RootLine { line_no } => {
                let line_no = *line_no;
                let mut best: Option<(usize, Path)> = None;
                for node in &self.nodes {
                    let s = model::section_at(&self.outline.sections, &node.head);
                    if s.end_line < line_no
                        && best.as_ref().is_none_or(|(end, _)| s.end_line > *end)
                    {
                        best = Some((s.end_line, node.head.clone()));
                    }
                }
                match best {
                    Some((_, p)) => (p, Some(line_no)),
                    None => return,
                }
            }
            RowKind::FileHeader | RowKind::Edit { .. } => return,
        };
        let Some(node) = find_node(&self.nodes, &path) else {
            return;
        };
        let (target, depth) = (node.target.clone(), node.depth);
        let section = model::section_at(&self.outline.sections, &target);
        let start_line = section.start_line;

        // Gates, in order: file backing, then writability.
        if self.raw.is_none() {
            self.status =
                Some("editing unavailable: this view has no file backing".to_string());
            return;
        }
        let writable = match std::fs::metadata(&self.path) {
            Ok(meta) if !meta.permissions().readonly() => {
                // A probe only: open for writing and drop the
                // handle immediately — never truncate.
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&self.path)
                    .is_ok()
            }
            _ => false,
        };
        if !writable {
            self.read_only = true;
            self.refresh_header();
            self.status = Some("editing unavailable: file is read-only".to_string());
            self.rebuild();
            return;
        }

        self.expanded.insert(path.clone());
        let cursor_line = entry_line.map(|n| n - start_line).unwrap_or(0);
        let section = model::section_at(&self.outline.sections, &target);
        let Some(state) = self.make_edit_state(path, section, depth, cursor_line) else {
            return;
        };
        self.live = make_live(
            &self.outline.lang,
            self.lines.clone(),
            self.highlights.as_ref(),
            state.start_line,
            state.orig_range,
        );
        self.edit = Some(state);
        // A fresh buffer starts with an empty edit-scope
        // search, stamped at the buffer's own version.
        self.search.edit_matches.clear();
        self.search.edit_current = None;
        self.search.edit_stale_since = None;
        self.search.edit_version = 0;
        self.status = Some(EDIT_HINT.to_string());
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Leave edit mode, dropping the buffer; the selection
    /// lands on the edited section's header row if present.
    /// Returns true when the whole session should end:
    /// a create session has no view to return to, so
    /// leaving its buffer quits the viewer (nothing was
    /// ever written to disk for it).
    fn exit_edit(&mut self) -> bool {
        let Some(edit) = self.edit.take() else {
            return self.create;
        };
        self.edit_drag = None;
        self.last_edit_click = None;
        self.live = None;
        // The edit-scope search lapses with the session
        // (the view scope, computed from the file's
        // lines, is untouched — the buffer was dropped).
        self.search.edit_matches.clear();
        self.search.edit_current = None;
        self.search.edit_stale_since = None;
        self.search.bar_open = false;
        let path = edit.path.clone();
        self.status = None;
        self.cursor_pos = None;
        self.rebuild();
        if let Some(i) = self.rows.iter().position(
            |r| matches!(&r.kind, RowKind::Section { head, .. } if *head == path),
        ) {
            self.selected = i;
        }
        self.ensure_selected_visible();
        self.create
    }

    /// Esc inside edit mode: ask before discarding a
    /// dirty buffer; a clean buffer exits at once. Returns
    /// true when the session should end (see `exit_edit`).
    fn esc_edit(&mut self) -> bool {
        let dirty = self.edit.as_ref().is_some_and(|e| e.dirty);
        if dirty {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Discard);
            }
            self.status =
                Some("Discard unsaved changes? y = discard · n/Esc = keep editing".to_string());
            false
        } else {
            self.exit_edit()
        }
    }

    /// Take the pending clipboard payload as an OSC 52
    /// sequence, if a copy/cut has produced one. The event
    /// loop calls this only after `Terminal::draw` has
    /// completed and flushed a frame, then writes the
    /// returned sequence to the same stdout and flushes it.
    pub fn take_clipboard_osc52(&mut self) -> Option<String> {
        self.clipboard_payload
            .take()
            .map(|text| clipboard::osc52_sequence(&text))
    }

    /// Ctrl+C / Ctrl+X in edit mode (item 4): copy or cut
    /// the active selection to the terminal clipboard via
    /// OSC 52. Copy is pure selection state — the buffer,
    /// its dirty flag/version, and the selection itself are
    /// all preserved. Cut first records the exact payload,
    /// then deletes the selection through `EditState`'s
    /// ordinary one-mutation path. With no selection both
    /// are explicit no-ops: a status note, no payload, and
    /// no guessed line copy.
    fn copy_or_cut_selection(&mut self, cut: bool) {
        let text = if cut {
            self.edit.as_mut().and_then(|edit| edit.cut_selection())
        } else {
            self.edit.as_ref().and_then(|edit| edit.selected_text())
        };
        let Some(text) = text else {
            self.clipboard_payload = None;
            self.status = Some("nothing selected".to_string());
            return;
        };
        let count = text.chars().count();
        self.clipboard_payload = Some(text);
        self.status = Some(format!(
            "{} {count} chars",
            if cut { "cut" } else { "copied" }
        ));
        if cut {
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    /// A bracketed-paste event, when the terminal/crossterm
    /// delivers one: insert its text into the edit buffer
    /// as ordinary text. Newlines (LF, CRLF, or a lone CR)
    /// split lines through the same `EditState::split`
    /// path as the Enter key; all other characters go
    /// through `insert_char`, so a leading character or
    /// split consumes an active selection exactly as typing
    /// does. Paste is ignored outside edit mode and while
    /// a confirmation is pending, mirroring key handling.
    pub fn handle_paste(&mut self, text: &str) {
        // With the AI panel open, the paste goes to its
        // input (newlines become spaces — the input is
        // one logical line).
        if self.ai.open {
            for c in text.chars() {
                self.ai_insert(if c == '\r' || c == '\n' { ' ' } else { c });
            }
            return;
        }
        // With the find bar open, the paste goes to the
        // query instead (newlines stripped — the query is
        // one line).
        if self.search.bar_open {
            let mut changed = false;
            for c in text.chars() {
                if c == '\r' || c == '\n' {
                    continue;
                }
                self.bar_insert(c);
                changed = true;
            }
            if changed {
                self.search_query_changed();
            }
            return;
        }
        if self.edit.as_ref().is_none_or(|edit| edit.pending.is_some()) {
            return;
        }
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    // CRLF is one line break, as is a lone CR.
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    if let Some(edit) = &mut self.edit {
                        edit.split();
                    }
                }
                '\n' => {
                    if let Some(edit) = &mut self.edit {
                        edit.split();
                    }
                }
                _ => {
                    if let Some(edit) = &mut self.edit {
                        edit.insert_char(c);
                    }
                }
            }
        }
        if self.edit.is_some() {
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    /// Reload the file from disk, discarding the edit
    /// buffer (the `y` answer to a refused save's reload
    /// offer). On success the loaded file is adopted
    /// wholesale and edit mode closes; on failure the
    /// buffer stays exactly as it was.
    ///
    /// In a create session this is the abandon path of the
    /// first save's absent-baseline guard: there is no
    /// on-disk outline of *this* session's to reload, so
    /// "reload" means opening the now-existing file as an
    /// ordinary view session — the create state (and its
    /// `[new file]` badge) is dropped along with the
    /// unsaved buffer.
    fn reload_from_disk(&mut self) {
        match outline::process_file(&self.path, &LazyProfiles::new(None)) {
            Ok(loaded) => {
                let was_create = self.create;
                let outline::Loaded {
                    outline,
                    lines,
                    tree_warning,
                    raw,
                } = loaded;
                self.outline = outline;
                self.lines = lines;
                self.tree_warning = tree_warning;
                self.raw = raw;
                self.create = false;
                // The file changed: the comments cache and
                // its parked fold state describe the old
                // text, and an armed force press lapses.
                self.comments = None;
                self.parked_expanded.clear();
                self.comments_force = false;
                // The AI conversation's context describes
                // the old text too: reset it (the panel,
                // if open, keeps a notice that it happened).
                self.reset_ai_conversation();
                self.nodes = model::build_tree(&self.outline.sections);
                self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
                self.refresh_header();
                self.prune_expanded();
                self.edit = None;
                self.edit_drag = None;
                self.last_edit_click = None;
                self.live = None;
                self.cursor_pos = None;
                self.status = Some(if was_create {
                    "opened the existing file — create buffer discarded".to_string()
                } else {
                    "reloaded from disk — edits discarded".to_string()
                });
                // Find: the file changed under the search —
                // recompute against the new text, clamping
                // the current match to its old position
                // when it survives. The edit scope lapses
                // with the session.
                self.search.edit_matches.clear();
                self.search.edit_current = None;
                self.search.edit_stale_since = None;
                if !self.search.query.is_empty() {
                    let old = self
                        .search
                        .current
                        .and_then(|i| self.search.matches.get(i).copied());
                    self.search.matches = self.compute_view_matches();
                    self.search.current =
                        crate::find::clamp_current(&self.search.matches, old);
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            Err(e) => {
                let reason = match e {
                    outline::LoadError::Failed(reason) => reason,
                    outline::LoadError::Skipped(notice) => notice,
                };
                if let Some(edit) = &mut self.edit {
                    edit.pending = None;
                }
                self.status = Some(format!("reload failed: {reason}"));
            }
        }
    }

    /// Ctrl+S in edit mode: save-and-stay.
    ///
    /// Hash guard first: the file is re-read and its hash
    /// compared with the hash captured at open / last save.
    /// A mismatch refuses the write and offers a reload
    /// (`Pending::Reload`) — the buffer is never written
    /// over someone else's change. When the guard passes,
    /// the buffer is spliced into a CLONE of the raw facts
    /// (so a failed write leaves the in-memory facts
    /// untouched), reconstructed, and written in place
    /// (truncate + write, never temp-file + rename). The
    /// written bytes are then re-parsed and adopted, and —
    /// the save-and-stay heart — if the edited section's
    /// index-path still resolves, edit mode continues on a
    /// fresh buffer over its new range; if it no longer
    /// resolves, the file is still saved and edit mode
    /// closes with a notice.
    /// Ctrl+S in a create session: the first save
    /// (Step 2 Stage 2).
    ///
    /// The create session's baseline is "file absent", so
    /// the guard is the mirror of `save_edit`'s hash guard:
    /// if the target exists on disk at save time, the save
    /// REFUSES — nothing is written — and offers the same
    /// `Pending::Reload` choice. Here "reload" (`y`) means
    /// abandoning the create buffer and opening the
    /// now-existing file as an ordinary view session (see
    /// `reload_from_disk`); any other key dismisses the
    /// refusal and keeps editing the unsaved buffer.
    ///
    /// The parent directory must exist: a missing parent
    /// fails the save with a status naming the directory
    /// (no directories are ever created), buffer intact.
    ///
    /// On success the buffer's bytes (each line's text
    /// joined with its own ending — a new line carries the
    /// OS-conventional default ending from Stage 1, no BOM,
    /// final newline exactly as typed) are written in place
    /// with the same `fs::write` as Step 1's save, and the
    /// session transitions to an ordinary view session by
    /// re-loading the just-written file through the normal
    /// load path (`outline::process_file` — the same path a
    /// normal open uses, raw facts and all), landing in
    /// VIEW mode with status `created`. If that re-load
    /// somehow fails on a file that was just written, the
    /// written bytes are adopted in memory instead (parsed
    /// via the published `outline_text` wrapper and
    /// `RawFile::parse`), so the session never stays a
    /// create session pointing at a file it just created.
    fn save_create(&mut self) {
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let buffer_lines: Vec<RawLine> = edit
            .lines
            .iter()
            .map(|l| RawLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();

        // Absent-baseline guard: the target must still be
        // absent. (`symlink_metadata`, so even a dangling
        // symlink counts as existing — never overwrite
        // anything the session did not create.)
        if std::path::Path::new(&self.path).symlink_metadata().is_ok() {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Reload);
            }
            self.status = Some(
                "file now exists on disk — save refused · y = open existing file & discard buffer · n/Esc = keep editing"
                    .to_string(),
            );
            return;
        }

        // Parent check: the directory must already exist.
        if let Some(parent) = std::path::Path::new(&self.path).parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                self.status = Some(format!(
                    "save failed: parent directory does not exist: {}",
                    parent.display()
                ));
                return;
            }
        }

        // Write the buffer bytes in place.
        let new_raw = RawFile {
            bom: false,
            lines: buffer_lines,
            hash: String::new(),
        };
        let bytes = new_raw.reconstruct();
        if let Err(e) = std::fs::write(&self.path, &bytes) {
            self.status = Some(format!("save failed: {e}"));
            return;
        }

        // Transition: adopt the just-written file exactly
        // as a normal open would load it.
        let loaded = match outline::process_file(&self.path, &LazyProfiles::new(None)) {
            Ok(loaded) => loaded,
            Err(_) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let (outline, lines) =
                    outline::outline_loaded(&self.path, &bytes, &text, &LazyProfiles::new(None));
                let mut loaded = outline::finish(outline, lines);
                loaded.raw = Some(RawFile::parse(&bytes));
                loaded
            }
        };
        let outline::Loaded {
            outline,
            lines,
            tree_warning,
            raw,
        } = loaded;
        self.outline = outline;
        self.lines = lines;
        self.tree_warning = tree_warning;
        self.raw = raw;
        self.create = false;
        self.comments = None;
        self.parked_expanded.clear();
        self.comments_force = false;
        self.nodes = model::build_tree(&self.outline.sections);
        self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
        self.refresh_header();
        self.expanded.clear();
        self.edit = None;
        self.edit_drag = None;
        self.last_edit_click = None;
        self.live = None;
        self.cursor_pos = None;
        self.status = Some("created".to_string());
        self.recompute_search_after_adoption();
        self.rebuild();
        // Land where a normal open lands: the first row
        // below the header.
        self.selected = if self.rows.len() > 1 { 1 } else { 0 };
        self.ensure_selected_visible();
    }

    fn save_edit(&mut self) {
        // A create session's Ctrl+S is the first save.
        if self.create {
            self.save_create();
            return;
        }
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let (orig_range, path) = (edit.orig_range, edit.path.clone());
        let buffer_lines: Vec<RawLine> = edit
            .lines
            .iter()
            .map(|l| RawLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();

        // Hash guard first.
        let disk_bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.status = Some(format!("save failed: {e}"));
                return;
            }
        };
        let Some(raw) = self.raw.as_ref() else {
            self.status = Some("save failed: this view has no file backing".to_string());
            return;
        };
        if rrg::rules::fnv1a_hex(&disk_bytes) != raw.hash {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Reload);
            }
            self.status = Some(
                "file changed on disk — save refused · y = reload & discard edits · n/Esc = keep editing"
                    .to_string(),
            );
            return;
        }

        // Splice on a clone, reconstruct, write in place.
        let mut new_raw = raw.clone();
        new_raw.splice(orig_range.0, orig_range.1, buffer_lines);
        let bytes = new_raw.reconstruct();
        if let Err(e) = std::fs::write(&self.path, &bytes) {
            self.status = Some(format!("save failed: {e}"));
            return;
        }
        self.raw = Some(new_raw);

        // Re-parse the written bytes and adopt the result.
        let text = match String::from_utf8(bytes.clone()) {
            Ok(text) => text,
            Err(_) => {
                // The splice only ever carries text the
                // pipeline already validated, so this is
                // unreachable in practice; fall back to a
                // full reload rather than guessing.
                self.reload_from_disk();
                return;
            }
        };
        let (outline, lines) =
            outline::outline_loaded(&self.path, &bytes, &text, &LazyProfiles::new(None));
        let loaded = outline::finish(outline, lines);
        self.outline = loaded.outline;
        self.lines = loaded.lines;
        self.tree_warning = loaded.tree_warning;
        self.comments = None;
        self.parked_expanded.clear();
        self.comments_force = false;
        self.nodes = model::build_tree(&self.outline.sections);
        self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
        self.refresh_header();
        self.prune_expanded();

        // Save-and-stay: re-enter the same section on a
        // fresh buffer over its new range, if it survives.
        let target_depth = find_node(&self.nodes, &path).map(|n| (n.target.clone(), n.depth));
        match target_depth {
            Some((target, depth)) => {
                let section = model::section_at(&self.outline.sections, &target);
                match self.make_edit_state(path.clone(), section, depth, 0) {
                    Some(state) => {
                        self.expanded.insert(path);
                        // The live provider's baseline is
                        // the new file state from here on.
                        let (start_line, orig_range) = (state.start_line, state.orig_range);
                        let lang = self.outline.lang.clone();
                        let file_lines = self.lines.clone();
                        if highlight::is_fallback_lang(&lang) {
                            // Static spans (see `make_live`):
                            // no live provider after a save
                            // either — the re-read above has
                            // already refreshed the at-open
                            // spans for the new file state.
                            self.live = None;
                        } else {
                            match &mut self.live {
                                Some(live) => live.rebaseline(
                                    lang,
                                    file_lines,
                                    self.highlights.as_ref(),
                                    start_line,
                                    orig_range,
                                ),
                                None => {
                                    self.live = Some(LiveHighlights::new(
                                        lang,
                                        file_lines,
                                        self.highlights.as_ref(),
                                        start_line,
                                        orig_range,
                                    ))
                                }
                            }
                        }
                        self.edit = Some(state);
                        self.status = Some("saved".to_string());
                    }
                    None => {
                        self.edit = None;
                        self.live = None;
                        self.status = Some("saved".to_string());
                    }
                }
            }
            None => {
                self.edit = None;
                self.live = None;
                self.cursor_pos = None;
                self.status = Some(
                    "saved — that section no longer exists in the new outline; edit closed"
                        .to_string(),
                );
            }
        }
        // The save refreshed (or closed) the buffer: no
        // mouse gesture survives into it.
        self.edit_drag = None;
        self.last_edit_click = None;
        self.recompute_search_after_adoption();
        self.rebuild();
        self.ensure_selected_visible();
    }

    fn handle_edit_key(&mut self, key: KeyEvent) -> bool {
        // A pending reload offer (a refused save) swallows
        // all keys: `y` reloads and discards the buffer —
        // in a create session, it opens the now-existing
        // file and discards the create buffer (see
        // `reload_from_disk`); any other key keeps editing
        // with the buffer intact.
        if self.edit.as_ref().is_some_and(|e| e.pending == Some(Pending::Reload)) {
            // Clipboard keys are inert while a confirmation
            // is pending: they must not accidentally count
            // as the generic "any other key" dismissal below.
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, KeyCode::Char('c' | 'C' | 'x' | 'X'))
            {
                return false;
            }
            match key.code {
                KeyCode::Char('y') => self.reload_from_disk(),
                _ => {
                    if let Some(edit) = &mut self.edit {
                        edit.pending = None;
                    }
                    self.status = Some(EDIT_HINT.to_string());
                }
            }
            return false;
        }
        // A pending discard confirmation swallows all keys.
        if self.edit.as_ref().is_some_and(|e| e.pending == Some(Pending::Discard)) {
            match key.code {
                KeyCode::Char('y') => return self.exit_edit(),
                KeyCode::Char('n') | KeyCode::Esc => {
                    if let Some(edit) = &mut self.edit {
                        edit.pending = None;
                    }
                    self.status = Some(EDIT_HINT.to_string());
                }
                _ => {}
            }
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => return self.esc_edit(),
            // Clipboard (item 4): Ctrl+C copies and
            // Ctrl+X cuts the selection via OSC 52.
            // Neither discards or exits; Esc remains the
            // discard path. The payload is emitted by the
            // event loop after the next frame (see
            // `take_clipboard_osc52`).
            KeyCode::Char('c' | 'C') if ctrl => self.copy_or_cut_selection(false),
            KeyCode::Char('x' | 'X') if ctrl => self.copy_or_cut_selection(true),
            KeyCode::Char('s') if ctrl => self.save_edit(),
            // Find in this section (Ctrl+F; `/` types
            // text here, so it cannot open the bar).
            KeyCode::Char('f' | 'F') if ctrl => self.open_find_bar(),
            KeyCode::Enter => {
                if let Some(edit) = &mut self.edit {
                    edit.split();
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            // Backspace: with Ctrl it deletes back to the
            // word-left target (or the selection, when one
            // is active) — editing fine-tuning item 2.
            // Crossterm reports a modified Backspace as
            // KeyCode::Backspace with the CONTROL modifier,
            // which is the form handled here.
            KeyCode::Backspace => {
                if let Some(edit) = &mut self.edit {
                    if ctrl {
                        edit.delete_word_left();
                    } else {
                        edit.backspace();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Delete => {
                if let Some(edit) = &mut self.edit {
                    edit.delete_forward();
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            // Arrows / Home / End: with Shift they EXTEND
            // the text selection (anchor + active cursor);
            // without, they move and collapse it. The
            // collapse rules live on `EditState`'s moves.
            // With Ctrl the arrows move by WORDS (item 2):
            // Ctrl+Shift extends the selection word-wise,
            // plain Ctrl moves and collapses it.
            KeyCode::Left => {
                if let Some(edit) = &mut self.edit {
                    if ctrl && shift {
                        edit.move_word_left_extend();
                    } else if ctrl {
                        edit.move_word_left();
                    } else if shift {
                        edit.move_left_extend();
                    } else {
                        edit.move_left();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Right => {
                if let Some(edit) = &mut self.edit {
                    if ctrl && shift {
                        edit.move_word_right_extend();
                    } else if ctrl {
                        edit.move_word_right();
                    } else if shift {
                        edit.move_right_extend();
                    } else {
                        edit.move_right();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Up => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.move_up_extend();
                    } else {
                        edit.move_up();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Down => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.move_down_extend();
                    } else {
                        edit.move_down();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Home => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.home_extend();
                    } else {
                        edit.home();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::End => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.end_extend();
                    } else {
                        edit.end();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if let Some(edit) = &mut self.edit {
                    edit.insert_char(c);
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            _ => {}
        }
        false
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        // Any key other than `m` itself disarms an armed
        // comments force press (see `toggle_comments`):
        // the "press m again" offer only survives until
        // the next keypress.
        if key.code != KeyCode::Char('m') {
            self.comments_force = false;
        }
        // A rendered-text selection (view mode / AI
        // panel) intercepts two keys before anything
        // else: Esc clears it — instead of quitting the
        // viewer or closing the panel — and Ctrl+C
        // copies it (in view mode Ctrl+C is otherwise
        // the established no-op; in the panel it was
        // inert). Any other key clears the selection as
        // a side effect of acting, so no stale highlight
        // survives the action it precedes. Two exceptions:
        // `a` with an outline selection (panel closed)
        // does NOT clear — the ask snapshots the
        // selection as its target instead (see
        // `selection_target`); and while the panel is
        // open, an outline selection is the marker of
        // what was sent, so panel keys leave it entirely
        // alone (Esc closes the panel, Ctrl+C is the
        // panel's own business then).
        if self.edit.is_none() && self.selection.is_some() {
            let sel = self.selection.unwrap();
            let ask_trigger = key.code == KeyCode::Char('a')
                && !self.ai.open
                && sel.region == crate::textsel::SelRegion::Outline;
            let sent_marker =
                self.ai.open && sel.region == crate::textsel::SelRegion::Outline;
            if !ask_trigger && !sent_marker {
                if key.code == KeyCode::Esc {
                    self.clear_selection();
                    return false;
                }
                if matches!(key.code, KeyCode::Char('c' | 'C'))
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    self.copy_rendered_selection();
                    return false;
                }
                self.clear_selection();
            }
        }
        // The find bar owns the keys while it is open, in
        // either mode.
        if self.search.bar_open {
            return self.handle_bar_key(key);
        }
        // The AI panel owns the keys while it is open
        // (it only opens in view mode).
        if self.ai.open {
            return self.handle_ai_key(key);
        }
        if self.edit.is_some() {
            return self.handle_edit_key(key);
        }
        match key.code {
            // Esc backs out of the viewer, exactly like q
            // (item 4); the final frame stays in scrollback.
            KeyCode::Esc => return true,
            KeyCode::Char('q') => return true,
            // Ctrl+C no longer quits and is deliberately a
            // no-op in view mode: copying a section from
            // view mode is not part of item 4. This arm
            // must precede plain `c` (compact toggle).
            KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => {}
            KeyCode::Char('c') => self.toggle_compact(),
            KeyCode::Char('m') => self.toggle_comments(),
            KeyCode::Char('t') => self.cycle_theme(),
            // AI ask (Phase 1, explain only): opens the
            // conversation panel — or the setup notice
            // when no key is configured.
            KeyCode::Char('a') => self.open_ai_panel(),
            // Find: `/` or Ctrl+F opens the bar; with a
            // live search and the bar closed, `n` / `N`
            // cycle (wrapping) and announce on the status
            // line.
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_find_bar()
            }
            KeyCode::Char('/') => self.open_find_bar(),
            KeyCode::Char('n') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.cycle_match(1)
            }
            KeyCode::Char('N') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.cycle_match(-1)
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.page(-1),
            KeyCode::PageDown => self.page(1),
            KeyCode::Char('g') => self.select_first(),
            KeyCode::Char('G') => self.select_last(),
            KeyCode::Enter => self.enter_edit(),
            KeyCode::Right => self.expand_deeper(),
            KeyCode::Left => self.collapse_selected(),
            _ => {}
        }
        false
    }

    /// The number of content rows in the viewport: the
    /// area's height minus the border rows when framed and
    /// minus the footer/status row when one renders. Mouse
    /// coordinates are checked against this, so the border,
    /// title and footer rows are never mistaken for content
    /// rows. Minimum 1, as before.
    fn content_height(&self) -> usize {
        (self.area.height as usize)
            .saturating_sub(if self.framed() { 2 } else { 0 })
            .saturating_sub(if self.has_footer_row() { 1 } else { 0 })
            .saturating_sub(if self.search.bar_open { 1 } else { 0 })
            .saturating_sub(if self.ai.open { self.panel_rows() } else { 0 })
            .max(1)
    }

    /// The AI panel's height in rows: ~40% of the
    /// terminal height, floored so the transcript,
    /// preview and input always fit, and capped so a
    /// tall terminal does not give the panel the run of
    /// the frame. One definition shared by
    /// `desired_height`, `content_height` and the draw,
    /// so they cannot drift.
    fn panel_rows(&self) -> usize {
        ((self.term_size.1 as usize * 2 / 5).clamp(5, 16))
            .min(self.term_size.1.saturating_sub(4).max(5) as usize)
    }

    /// The footer's position indicator: `line X / Y`,
    /// where X is the selected row's displayed source line
    /// and Y the total displayed line count.
    fn position_indicator(&self) -> String {
        let total = if self.create {
            self.edit.as_ref().map_or(self.lines.len(), |e| e.lines.len())
        } else {
            (self.lines.len() as isize + self.edit.as_ref().map_or(0, |e| e.delta())).max(1)
                as usize
        };
        let x = if self.rows.is_empty() {
            1
        } else {
            let row = &self.rows[self.selected.min(self.rows.len() - 1)];
            match &row.kind {
                RowKind::FileHeader => 1,
                RowKind::Edit { index } => self
                    .edit
                    .as_ref()
                    .map_or(1, |e| e.start_line + index),
                RowKind::Body { line_no, .. } | RowKind::RootLine { line_no } => {
                    parse_leading_number(&row.text).unwrap_or_else(|| {
                        // The row text normally carries the
                        // displayed number; fall back to the
                        // stored number shifted by the live
                        // delta when below the buffer (the
                        // `EditRows::displayed` rule).
                        match &self.edit {
                            Some(edit) if *line_no > edit.orig_range.1 => {
                                (*line_no as isize + edit.delta()).max(1) as usize
                            }
                            _ => *line_no,
                        }
                    })
                }
                RowKind::Section { .. } => parse_leading_number(&row.text).unwrap_or(1),
            }
        };
        format!("line {x} / {total}")
    }

    /// Build the footer row's line for a footer of the
    /// given width: an effective status message takes the
    /// footer (with the position indicator right-aligned
    /// when it fits); otherwise the hint badges (when
    /// `footer_hints` is on) plus the indicator; otherwise
    /// — hints off in edit mode — the plain `EDIT_HINT`
    /// line, exactly as before the chrome pass.
    fn footer_line(&self, width: usize) -> Line<'static> {
        let ui = self.theme.ui().clone();
        if let Some(status) = self.effective_status() {
            let pending = self
                .edit
                .as_ref()
                .is_some_and(|e| e.pending.is_some());
            let style = if pending {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let indicator = self.position_indicator();
            let mut spans = vec![Span::styled(status.to_string(), style)];
            if let Some(pad) = right_align_pad(status, &indicator, width) {
                spans.push(Span::raw(" ".repeat(pad)));
                spans.push(Span::raw(indicator));
            }
            return Line::from(spans);
        }
        if ui.footer_hints {
            let hints: &[(&str, &str, &str)] = if self.edit.is_some() {
                EDIT_HINTS
            } else {
                VIEW_HINTS
            };
            // Each badge is segments over one base style:
            // the padding and the key, then the label. The
            // theme's `hint_key` / `hint_label` styles are
            // patched over the base for their segment —
            // with no overrides both patches are the empty
            // style, so every cell renders exactly as the
            // single-span badges did.
            let badge_style = Style::default().fg(Color::Black).bg(ui.accent);
            let key_style = badge_style.patch(ui.hint_key);
            let label_style = badge_style.patch(ui.hint_label);
            let mut spans: Vec<Span> = Vec::new();
            let mut used = 0usize;
            // No separator spans between badges: each
            // badge carries its own padding spaces, and
            // with the `t theme` badge added, separators
            // on top pushed the row past what an 80-column
            // framed footer can hold alongside the position
            // indicator — the indicator (which yields only
            // when it cannot fit) stopped fitting at the
            // commonest width. Two spaces of the badges'
            // own padding still separate them visually.
            for &(id, key, default_label) in hints {
                // A theme may rename the label, or hide it
                // with an empty string; the key is never
                // touched — it names the real binding.
                let label = ui.hint_label_text(id).unwrap_or(default_label);
                spans.push(Span::styled(" ", badge_style));
                spans.push(Span::styled(key.to_string(), key_style));
                used += 1 + UnicodeWidthStr::width(key);
                if label.is_empty() {
                    spans.push(Span::styled(" ", badge_style));
                    used += 1;
                } else {
                    let segment = format!(" {label} ");
                    used += UnicodeWidthStr::width(segment.as_str());
                    spans.push(Span::styled(segment, label_style));
                }
            }
            let indicator = self.position_indicator();
            if let Some(pad) = right_align_pad_width(used, &indicator, width) {
                spans.push(Span::raw(" ".repeat(pad)));
                spans.push(Span::raw(indicator));
            }
            return Line::from(spans);
        }
        // Hints off, no message: the only remaining footer
        // case is the plain edit hint.
        match self.status.as_deref() {
            Some(s) => Line::from(Span::styled(s.to_string(), Style::default())),
            None => Line::from(""),
        }
    }

    /// The edit block's first and last row indices in
    /// `rows` (the buffer's display rows are contiguous),
    /// when an edit session is rendering.
    fn edit_block_bounds(&self) -> Option<(usize, usize)> {
        let first = self
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::Edit { .. }))?;
        let last = self
            .rows
            .iter()
            .rposition(|r| matches!(r.kind, RowKind::Edit { .. }))?;
        Some((first, last))
    }

    /// Map a model row index + a column within that row to
    /// a buffer position (item 3), or `None` when the row
    /// is not the edit block's. A row index past the last
    /// model row (blank viewport space below the content)
    /// maps to the buffer's end position. With
    /// `clamp_to_block` (drags), a row outside the block
    /// clamps to the nearest block row instead of being
    /// ignored — a drag that strays over the surrounding
    /// outline rows still extends to the block's edge.
    fn edit_position_at(
        &self,
        row_idx: usize,
        col: usize,
        clamp_to_block: bool,
    ) -> Option<(usize, usize)> {
        let edit = self.edit.as_ref()?;
        let (first, last) = self.edit_block_bounds()?;
        if row_idx >= self.rows.len() {
            return Some(edit.buffer_end());
        }
        let idx = if matches!(self.rows[row_idx].kind, RowKind::Edit { .. }) {
            row_idx
        } else if clamp_to_block {
            if row_idx < first {
                first
            } else {
                last
            }
        } else {
            return None;
        };
        let width = model::gutter_width(self.lines.len(), edit.delta());
        Some(edit.position_at_display(width, idx - first, col))
    }

    /// Edit-mode left press (item 3): place the cursor in
    /// the buffer — or, on a second press on the same cell
    /// within ~350 ms, select the run under the pointer.
    /// Presses on the file header, the status line, rows
    /// outside the edit block, or anywhere outside the
    /// viewport are ignored; a press in blank space below
    /// the last model row lands on the buffer's end. While
    /// a confirmation is pending (discard / reload), the
    /// mouse is ignored entirely, exactly as the keyboard
    /// is swallowed by the prompt.
    fn handle_edit_mouse_down(&mut self, m: MouseEvent) {
        if self.edit.as_ref().is_some_and(|e| e.pending.is_some()) {
            self.edit_drag = None;
            return;
        }
        let (content_x, content_y) = self.content_origin();
        if m.column < content_x || m.column >= content_x + self.content_width() {
            return;
        }
        let content_h = self.content_height();
        if m.row < content_y || m.row >= content_y + content_h as u16 {
            return; // above the content, or on the footer/border rows
        }
        let row_idx = self.first_rendered_index() + (m.row - content_y) as usize;
        let col = (m.column - content_x) as usize;
        let Some(pos) = self.edit_position_at(row_idx, col, false) else {
            self.edit_drag = None;
            return;
        };
        // Double-click: a second press on the same cell
        // within the window selects the run there.
        let now = Instant::now();
        if let Some((t, c, r)) = self.last_edit_click {
            if c == m.column && r == m.row && now.duration_since(t) < Duration::from_millis(350) {
                self.last_edit_click = None;
                let range = self.edit.as_mut().and_then(|e| e.select_run_at(pos));
                self.edit_drag = Some(EditDrag {
                    anchor: range.map_or(pos, |(start, _)| start),
                    word: range,
                });
                self.rebuild();
                return;
            }
        }
        self.last_edit_click = Some((now, m.column, m.row));
        if let Some(edit) = &mut self.edit {
            edit.mouse_place(pos);
        }
        self.edit_drag = Some(EditDrag {
            anchor: pos,
            word: None,
        });
        self.rebuild();
    }

    /// Edit-mode drag (item 3): the selection's active end
    /// follows the pointer, anchored at the press position
    /// (or extending word-wise from a double-click's run).
    /// Edge auto-scroll is event-driven and deliberately
    /// simple: a drag event reported above the viewport
    /// scrolls up one display row and targets the first
    /// visible row; one reported below the viewport
    /// (including over the status line) scrolls down one
    /// row and targets the last visible row. There is no
    /// timer — a pointer held still at the edge does not
    /// keep scrolling.
    fn handle_edit_mouse_drag(&mut self, m: MouseEvent) {
        let Some(drag) = self.edit_drag else {
            return;
        };
        if self.edit.as_ref().is_some_and(|e| e.pending.is_some()) {
            return;
        }
        let (content_x, content_y) = self.content_origin();
        let content_h = self.content_height();
        let col = m.column.saturating_sub(content_x) as usize;
        let row_idx = if m.row < content_y {
            self.scroll_by(-1);
            self.first_rendered_index()
        } else if m.row >= content_y + content_h as u16 {
            self.scroll_by(1);
            self.first_rendered_index() + content_h - 1
        } else {
            self.first_rendered_index() + (m.row - content_y) as usize
        };
        let Some(pos) = self.edit_position_at(row_idx, col, true) else {
            return;
        };
        match drag.word {
            // Extending a double-click's run: word-wise —
            // the active end jumps to the run boundary on
            // the pointer's side, the run's other edge
            // becomes the fixed end; back inside the run,
            // the original selection is restored.
            Some((start, end)) => {
                let target = self.edit.as_ref().and_then(|e| e.run_range_at(pos));
                if pos < start {
                    let to = target.map_or(pos, |(s, _)| s);
                    if let Some(edit) = &mut self.edit {
                        edit.mouse_extend(end, to);
                    }
                } else if pos > end {
                    let to = target.map_or(pos, |(_, e)| e);
                    if let Some(edit) = &mut self.edit {
                        edit.mouse_extend(start, to);
                    }
                } else if let Some(edit) = &mut self.edit {
                    edit.mouse_extend(start, end);
                }
            }
            None => {
                if let Some(edit) = &mut self.edit {
                    edit.mouse_extend(drag.anchor, pos);
                }
            }
        }
        self.rebuild();
    }

    /// Forget any rendered-text selection (and the
    /// text extracted for it). Clicking elsewhere,
    /// scrolling, a keypress, or a mode/view switch all
    /// land here — the selection is a transient
    /// reading aid, not a state the viewer keeps.
    fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_text.clear();
    }

    /// The screen rect a selection region is clamped
    /// to: the outline's content rect, or the AI
    /// panel's outer rect from the last draw.
    fn selection_region_rect(
        &self,
        region: crate::textsel::SelRegion,
    ) -> Option<Rect> {
        match region {
            crate::textsel::SelRegion::Outline => {
                let (x, y) = self.content_origin();
                Some(Rect::new(
                    x,
                    y,
                    self.content_width(),
                    self.content_height() as u16,
                ))
            }
            crate::textsel::SelRegion::Panel => self.ai.outer_rect,
        }
    }

    /// Clamp a pointer position into a region's rect.
    fn clamp_to_region(
        &self,
        region: crate::textsel::SelRegion,
        column: u16,
        row: u16,
    ) -> (u16, u16) {
        let Some(r) = self.selection_region_rect(region) else {
            return (column, row);
        };
        if r.width == 0 || r.height == 0 {
            return (column, row);
        }
        (
            column.clamp(r.x, r.x + r.width - 1),
            row.clamp(r.y, r.y + r.height - 1),
        )
    }

    /// A left-press in view mode or the AI panel:
    /// record it as a `PendingPress` when it lands in a
    /// selectable region (the outline content, or the
    /// open panel). Returns true when the press was
    /// recorded (and so consumed). A press anywhere
    /// else falls through to the ordinary dispatch —
    /// and, like any click elsewhere, clears an
    /// existing selection (the caller does that).
    fn press_begin(&mut self, column: u16, row: u16) -> bool {
        use crate::textsel::SelRegion;
        if self.search.bar_open {
            // The find bar owns the mouse while it is
            // open, exactly as before selections existed.
            return false;
        }
        if self.ai.open {
            if let Some(r) = self.ai.outer_rect {
                if column >= r.x
                    && column < r.x + r.width
                    && row >= r.y
                    && row < r.y + r.height
                {
                    self.press = Some(PendingPress {
                        region: SelRegion::Panel,
                        column,
                        row,
                        outline_idx: None,
                        suppressed: false,
                        down_at: Instant::now(),
                    });
                    self.clear_selection();
                    return true;
                }
            }
        }
        let (ox, oy) = self.content_origin();
        let ow = self.content_width();
        let oh = self.content_height() as u16;
        if column < ox || column >= ox + ow || row < oy || row >= oy + oh {
            return false;
        }
        let idx = self.first_rendered_index() + (row - oy) as usize;
        if idx >= self.rows.len()
            || matches!(self.rows[idx].kind, RowKind::FileHeader)
        {
            return false;
        }
        // The double-click bookkeeping, as the old
        // press-time handler ran it: a second press on
        // the same row within 350 ms belongs to the
        // same click, and its release must not re-act.
        let now = Instant::now();
        let mut suppressed = false;
        if let Some((t, r)) = self.last_click {
            if r == idx && now.duration_since(t) < Duration::from_millis(350) {
                suppressed = true;
                self.last_click = None;
            }
        }
        // Row selection still lands on the press,
        // exactly as before; only the section toggle is
        // deferred to the release, so a drag can
        // supersede the click entirely.
        self.selected = idx;
        self.press = Some(PendingPress {
            region: SelRegion::Outline,
            column,
            row,
            outline_idx: Some(idx),
            suppressed,
            down_at: now,
        });
        self.clear_selection();
        true
    }

    /// A left-drag: once the pointer crosses the drag
    /// threshold from the recorded press, the press
    /// becomes a text selection and its click is
    /// forgotten. Consumed whenever a press is live.
    fn press_drag(&mut self, column: u16, row: u16) -> bool {
        let Some(p) = self.press else {
            return false;
        };
        let at = self.clamp_to_region(p.region, column, row);
        if let Some(sel) = &mut self.selection {
            sel.end = at;
            return true;
        }
        if !crate::textsel::drag_crossed((p.column, p.row), at) {
            return true; // still just a press, so far
        }
        self.selection = Some(crate::textsel::TextSelection {
            region: p.region,
            anchor: (p.column, p.row),
            end: at,
        });
        true
    }

    /// A left-release: finalise a drag selection (it
    /// stays, for Ctrl+C), or perform the deferred
    /// click the press recorded. Consumed whenever a
    /// press was live.
    fn press_end(&mut self, column: u16, row: u16) -> bool {
        let Some(p) = self.press.take() else {
            return false;
        };
        if self.selection.is_some_and(|s| s.region == p.region) {
            let at = self.clamp_to_region(p.region, column, row);
            if let Some(sel) = &mut self.selection {
                sel.end = at;
            }
            return true;
        }
        match p.region {
            crate::textsel::SelRegion::Outline => {
                // While the AI panel is open it owns the
                // clicks: an outline press there only
                // ever served a possible drag.
                if !self.ai.open && !p.suppressed {
                    if let Some(idx) = p.outline_idx {
                        self.last_click = Some((p.down_at, idx));
                        if let Some(RowKind::Section { head, .. }) =
                            self.rows.get(idx).map(|r| &r.kind)
                        {
                            let head = head.clone();
                            self.toggle(&head);
                            self.ensure_selected_visible();
                        }
                    }
                }
            }
            crate::textsel::SelRegion::Panel => {
                self.panel_click_release(column, row)
            }
        }
        true
    }

    /// A plain click released inside the AI panel: a
    /// click on the title row is the provider/model
    /// chip — it toggles the switcher dropdown; a click
    /// on a thinking header toggles that block. While
    /// the dropdown or the form is open, other panel
    /// clicks do nothing.
    fn panel_click_release(&mut self, _column: u16, row: u16) {
        if self.ai.outer_rect.is_some_and(|r| row == r.y) {
            self.ai_toggle_dropdown();
            return;
        }
        if self.ai.dropdown.is_some() || self.ai.form.is_some() {
            return;
        }
        if let Some(&(_, entry)) = self
            .ai
            .thinking_hits
            .iter()
            .find(|(rw, _)| *rw == row)
        {
            self.ai_toggle_thinking(entry);
        }
    }

    /// Ctrl+C with a rendered-text selection: hand the
    /// extracted text to the terminal as OSC 52 (via
    /// `clipboard_payload`, like the edit-mode copy)
    /// and report the count on the status line.
    fn copy_rendered_selection(&mut self) {
        if self.selection_text.is_empty() {
            return;
        }
        let n = self.selection_text.chars().count();
        self.clipboard_payload = Some(self.selection_text.clone());
        self.status = Some(format!("copied {n} chars"));
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        // Rendered-text selection (view mode and the AI
        // panel; edit mode keeps its own mouse path
        // untouched below): a press is recorded, a drag
        // past the threshold selects, a release either
        // finalises the selection or performs the
        // deferred click. Scrolling clears a selection.
        if self.edit.is_none() {
            match m.kind {
                // Right-click inside an active outline
                // selection (panel closed) asks about the
                // selection — the mouse twin of pressing
                // `a` with one. Anywhere else, or with no
                // selection, a right-click does nothing.
                MouseEventKind::Down(MouseButton::Right) => {
                    if self.ai_ask_from_selection_at(m.column, m.row) {
                        return;
                    }
                }
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    self.clear_selection();
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if self.press_begin(m.column, m.row) {
                        return;
                    }
                    self.clear_selection();
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if self.press_drag(m.column, m.row) {
                        return;
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if self.press_end(m.column, m.row) {
                        return;
                    }
                }
                _ => {}
            }
        }
        // The AI panel owns the mouse while it is open:
        // the wheel scrolls the transcript, a click on a
        // thinking header toggles it, and nothing reaches
        // the rows behind it.
        if self.ai.open {
            match m.kind {
                MouseEventKind::ScrollDown => self.ai_scroll(3),
                MouseEventKind::ScrollUp => self.ai_scroll(-3),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(&(_, entry)) = self
                        .ai
                        .thinking_hits
                        .iter()
                        .find(|(row, _)| *row == m.row)
                    {
                        self.ai_toggle_thinking(entry);
                    }
                }
                _ => {}
            }
            return;
        }
        // The find bar owns the mouse while it is open:
        // its buttons act, the wheel still scrolls, and
        // nothing else reaches the rows or the buffer.
        if self.search.bar_open {
            match m.kind {
                MouseEventKind::ScrollDown => self.scroll_by(3),
                MouseEventKind::ScrollUp => self.scroll_by(-3),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(button) = self.bar_button_at(m.column, m.row) {
                        match button {
                            BarButton::Prev => self.cycle_match(-1),
                            BarButton::Next => self.cycle_match(1),
                            BarButton::Close => self.close_find_bar(true),
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        match m.kind {
            // The wheel scrolls the viewport by display
            // rows in both modes (in edit mode it has always
            // done so): the cursor and any selection are
            // untouched — only `scroll` moves.
            MouseEventKind::ScrollDown => self.scroll_by(3),
            MouseEventKind::ScrollUp => self.scroll_by(-3),
            // Edit mode (item 3): press / drag / release
            // drive the buffer's cursor and selection.
            MouseEventKind::Down(MouseButton::Left) if self.edit.is_some() => {
                self.handle_edit_mouse_down(m)
            }
            MouseEventKind::Drag(MouseButton::Left) if self.edit.is_some() => {
                self.handle_edit_mouse_drag(m)
            }
            MouseEventKind::Up(MouseButton::Left) if self.edit.is_some() => {
                self.edit_drag = None;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // View mode: clicks outside the content rect
                // (border, title and footer rows included)
                // do nothing.
                let (content_x, content_y) = self.content_origin();
                let content_h = self.content_height();
                if m.column < content_x
                    || m.column >= content_x + self.content_width()
                    || m.row < content_y
                    || m.row >= content_y + content_h as u16
                {
                    return;
                }
                let idx = self.first_rendered_index() + (m.row - content_y) as usize;
                if idx >= self.rows.len() {
                    return;
                }
                // A double-click is a single click in Step 0: a
                // second press on the same row within 350 ms is
                // the same click, not a second toggle.
                let now = Instant::now();
                if let Some((t, r)) = self.last_click {
                    if r == idx && now.duration_since(t) < Duration::from_millis(350) {
                        self.last_click = None;
                        return;
                    }
                }
                self.last_click = Some((now, idx));
                if matches!(self.rows[idx].kind, RowKind::FileHeader) {
                    return;
                }
                self.selected = idx;
                if let RowKind::Section { head, .. } = &self.rows[idx].kind {
                    let head = head.clone();
                    self.toggle(&head);
                    self.ensure_selected_visible();
                }
            }
            _ => {}
        }
    }
}

/// Find the display node with the given head path. Iterative
/// (explicit stack): the display tree can be as deep as the
/// section tree itself.
fn find_node<'a>(nodes: &'a [Node], head: &Path) -> Option<&'a Node> {
    let mut stack: Vec<&Node> = nodes.iter().collect();
    while let Some(n) = stack.pop() {
        if n.head == *head {
            return Some(n);
        }
        stack.extend(n.children.iter());
    }
    None
}

/// Parse the leading (displayed) line number from a row's
/// text: optional leading spaces, then a run of digits.
/// `None` when the row does not start with a number (the
/// file header, a wrap continuation, …).
fn parse_leading_number(text: &str) -> Option<usize> {
    let trimmed = text.trim_start_matches(' ');
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// Padding that right-aligns `indicator` in a footer of
/// `width` columns after text `left`: `Some(pad)` when at
/// least one separating space fits, else `None` (the
/// indicator is dropped — the left content takes priority).
/// The change signature the theme live-reload watch
/// compares: `(mtime, len)` of the file, or `None` when
/// it is absent (or its metadata cannot be read). The
/// length rides along so a same-tick rewrite of different
/// content still registers on coarse-mtime filesystems.
fn file_signature(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let md = std::fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn right_align_pad(left: &str, indicator: &str, width: usize) -> Option<usize> {
    right_align_pad_width(UnicodeWidthStr::width(left), indicator, width)
}

fn right_align_pad_width(left_width: usize, indicator: &str, width: usize) -> Option<usize> {
    let iw = UnicodeWidthStr::width(indicator);
    if left_width + 1 + iw > width {
        None
    } else {
        Some(width - left_width - iw)
    }
}

/// Truncate `text` in the MIDDLE with `…` when its display
/// width exceeds `width`: the head and tail are kept, the
/// middle is cut. Used for the border title (the file
/// header), whose ends — the path's start and its badges —
/// are both informative.
fn truncate_middle(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= width {
        return text.to_string();
    }
    if width == 1 {
        return "…".to_string();
    }
    let budget = width - 1; // the ellipsis takes one cell
    let left_budget = budget / 2;
    let right_budget = budget - left_budget;
    let mut left = String::new();
    let mut used = 0usize;
    for c in text.chars() {
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > left_budget {
            break;
        }
        used += w;
        left.push(c);
    }
    let mut right = String::new();
    let mut used = 0usize;
    for c in text.chars().rev() {
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > right_budget {
            break;
        }
        used += w;
        right.insert(0, c);
    }
    format!("{left}…{right}")
}

/// The view-mode clip marker (long-line handling, Feature
/// 2): when a row's display width exceeds the frame width,
/// the row would be hard-clipped at the right edge with no
/// sign anything was cut — so the LAST visible cell shows
/// `…` (the same glyph `--dump` uses for truncated
/// descriptions), replacing the final visible glyph.
///
/// Purely a frame-render behaviour, applied in `draw` to
/// view-mode rows only (section headers, body rows,
/// root-line rows and the file header alike): the model's
/// row text never changes, `--dump` output and the goldens
/// are untouched, and edit mode is not affected (its buffer
/// soft-wraps instead — Feature 1). A row that fits, or
/// fills the width exactly, is returned unchanged: the
/// marker appears if and only if the row is clipped.
///
/// Widths are terminal display widths (`unicode_width`,
/// the same measure ratatui clips by), never byte or char
/// counts, so a multi-byte glyph is never split: glyphs are
/// kept whole while they fit in the cells before the
/// marker's cell; a wide glyph that would straddle the
/// boundary is dropped and the gap padded with spaces, so
/// the marker always lands exactly in the last cell.
fn with_clip_marker(row: &Row, width: usize) -> Cow<'_, Row> {
    if width == 0 {
        return Cow::Borrowed(row);
    }
    let total: usize = row
        .text
        .chars()
        .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
        .sum();
    if total <= width {
        return Cow::Borrowed(row);
    }
    // Reserve the last cell for the marker; keep whole
    // glyphs while they fit before it.
    let limit = width - 1;
    let mut used = 0usize;
    let mut keep = 0usize; // glyphs kept, in characters
    for ch in row.text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > limit {
            break;
        }
        used += w;
        keep += 1;
    }
    let mut text: String = row.text.chars().take(keep).collect();
    // A wide glyph dropped at the boundary leaves a gap:
    // pad it so the marker sits in the last cell exactly.
    text.extend(std::iter::repeat_n(' ', limit - used));
    text.push('…');
    // Styled spans are character offsets over the row text:
    // clamp them to the kept prefix (a span crossing the
    // boundary is cut at it, one past it is dropped), so
    // `row_line`'s slicing stays in bounds. The marker
    // itself is unstyled, like the gutter prefix.
    let spans = row
        .spans
        .iter()
        .filter_map(|&(s, e, group)| {
            if s >= keep {
                None
            } else {
                Some((s, e.min(keep), group))
            }
        })
        .collect();
    // The find overlay clamps the same way.
    let search = row
        .search
        .iter()
        .filter_map(|&(s, e, current)| {
            if s >= keep {
                None
            } else {
                Some((s, e.min(keep), current))
            }
        })
        .collect();
    Cow::Owned(Row {
        text,
        kind: row.kind.clone(),
        spans,
        reversed: row.reversed,
        search,
    })
}

/// One row as a ratatui line: the text is cut into runs of
/// equal (highlight group, reversed) cells — unstyled gaps
/// (the gutter prefix included) in the default style,
/// styled runs in their group's style. REVERSED is added
/// over a run when the whole row is the viewer's selection
/// (`selected`), or when the run lies inside the row's
/// text-selection overlay (`Row::reversed`, edit mode) —
/// in both cases over whatever style the cells already
/// carry, coloured or not.
fn row_line(row: &Row, selected: bool, theme: &Theme) -> Line<'static> {
    let n = row.text.chars().count();
    if n == 0 {
        let base = if selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        return Line::from(Span::styled(row.text.clone(), base));
    }
    // Per-cell highlight group (spans are the only source;
    // later spans win, as in `expand_tabs_styled`).
    let mut groups: Vec<Option<Group>> = vec![None; n];
    for &(s, e, g) in &row.spans {
        for cell in groups.iter_mut().take(e.min(n)).skip(s) {
            *cell = Some(g);
        }
    }
    // Per-cell reversed flag: the whole-row selection, or
    // the text-selection overlay range.
    let mut reversed = vec![selected; n];
    if let Some((s, e)) = row.reversed {
        for cell in reversed.iter_mut().take(e.min(n)).skip(s) {
            *cell = true;
        }
    }
    // Per-cell find overlay (see `Row::search`): a match
    // cell, flagged when it is the current match. Empty
    // on every searchless row, which therefore renders
    // exactly as before find existed.
    let mut searches: Vec<Option<bool>> = vec![None; n];
    for &(s, e, current) in &row.search {
        for cell in searches.iter_mut().take(e.min(n)).skip(s) {
            *cell = Some(current);
        }
    }
    // Per-cell fold-marker flag (chrome pass): a `▶`/`▼`
    // before the row's first `|` is the fold marker in the
    // gutter; it takes the theme's accent foreground.
    let chars: Vec<char> = row.text.chars().collect();
    let bar = chars.iter().position(|&c| c == '|').unwrap_or(n);
    let marker: Vec<bool> = chars
        .iter()
        .enumerate()
        .map(|(i, &c)| i < bar && (c == '▶' || c == '▼'))
        .collect();
    // Character index → byte index into `row.text`.
    let mut byte_idx: Vec<usize> = row.text.char_indices().map(|(b, _)| b).collect();
    byte_idx.push(row.text.len());
    let text = &row.text;
    let mut spans: Vec<Span> = Vec::new();
    let mut i = 0;
    while i < n {
        let (g, r, mk, srch) = (groups[i], reversed[i], marker[i], searches[i]);
        let mut j = i + 1;
        while j < n
            && groups[j] == g
            && reversed[j] == r
            && marker[j] == mk
            && searches[j] == srch
        {
            j += 1;
        }
        let mut style = match g {
            Some(g) => theme.style(g),
            None => Style::default(),
        };
        if let Some(current) = srch {
            // A match patches its style over the syntax
            // group (the [ui] entries set both colors, so
            // the match reads as a solid block); the
            // current match takes the stronger entry.
            style = style.patch(if current {
                theme.ui().search_current
            } else {
                theme.ui().search_match
            });
        }
        if mk {
            // Accent foreground only: the run's background
            // and other style aspects are preserved.
            style = style.fg(theme.ui().accent);
        }
        if r {
            style = style.add_modifier(Modifier::REVERSED);
        }
        spans.push(Span::styled(
            text[byte_idx[i]..byte_idx[j]].to_string(),
            style,
        ));
        i = j;
    }
    Line::from(spans)
}

fn draw(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    model.area = area;
    model.clamp_scroll();
    let ui = model.theme.ui().clone();
    let framed = model.framed();
    // The outer area gets the border when framed; the
    // content and footer live in the block's inner area.
    // Unframed, the inner area is the whole area.
    let inner = if framed {
        let mut border_style = Style::default().fg(ui.accent);
        if let Some(bg) = ui.chrome_background {
            border_style = border_style.bg(bg);
        }
        let mut block_style = Style::default();
        if let Some(bg) = ui.chrome_background {
            block_style = block_style.bg(bg);
        }
        let title = truncate_middle(
            &model.header,
            area.width.saturating_sub(2) as usize,
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(match ui.border {
                BorderStyle::Rounded => BorderType::Rounded,
                _ => BorderType::Plain,
            })
            .border_style(border_style)
            .style(block_style)
            .title(title);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    };
    // The find bar, when open, takes the inner area's
    // first row; the content and footer split what is
    // below it.
    let bar_layout = if model.search.bar_open && inner.height > 0 {
        Some(model.bar_layout(inner.width as usize))
    } else {
        None
    };
    let (bar_rect, inner) = if bar_layout.is_some() {
        (
            Some(Rect::new(inner.x, inner.y, inner.width, 1)),
            Rect::new(
                inner.x,
                inner.y + 1,
                inner.width,
                inner.height.saturating_sub(1),
            ),
        )
    } else {
        (None, inner)
    };
    // Split the inner area: the footer row is its last row
    // when a footer renders; the content gets the rest.
    let has_footer = model.has_footer_row();
    let (content_rect, footer_rect) = if has_footer && inner.height > 0 {
        let footer = Rect::new(
            inner.x,
            inner.y + inner.height - 1,
            inner.width,
            1,
        );
        let content = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        );
        (content, Some(footer))
    } else {
        (inner, None)
    };
    // The AI panel, when open, takes the content area's
    // bottom rows (still above the footer); the outline
    // keeps what is above it.
    let (content_rect, panel_rect) = if model.ai.open && content_rect.height > 2 {
        let ph = (model.panel_rows() as u16).min(content_rect.height - 1);
        (
            Rect::new(
                content_rect.x,
                content_rect.y,
                content_rect.width,
                content_rect.height - ph,
            ),
            Some(Rect::new(
                content_rect.x,
                content_rect.y + content_rect.height - ph,
                content_rect.width,
                ph,
            )),
        )
    } else {
        (content_rect, None)
    };
    let first = model.first_rendered_index();
    let end = (first + content_rect.height as usize).min(model.rows.len());
    let mut lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(first));
    // View mode only: a row wider than the content gets the
    // clip marker (see `with_clip_marker`). An edit session
    // renders its buffer soft-wrapped (Feature 1) and its
    // other rows as before — no marker while editing.
    let view_mode = model.edit.is_none();
    // While a text selection is active in the edit buffer,
    // the whole-row selection reversal steps aside: the
    // reversed cells are exactly the selected ones (each
    // edit row's `Row::reversed` overlay), with the
    // terminal cursor marking the active end.
    let text_selection = model
        .edit
        .as_ref()
        .is_some_and(|e| e.has_selection());
    for (i, row) in model.rows[first..end].iter().enumerate() {
        let row = if view_mode {
            with_clip_marker(row, content_rect.width as usize)
        } else {
            Cow::Borrowed(row)
        };
        lines.push(row_line(
            &row,
            first + i == model.selected && !text_selection,
            &model.theme,
        ));
    }
    // The content's base style carries the theme's overall
    // background, so padded / empty cells are tinted too.
    let mut content_style = Style::default();
    if let Some(bg) = ui.background {
        content_style = content_style.bg(bg);
    }
    frame.render_widget(Paragraph::new(lines).style(content_style), content_rect);
    if let Some(footer) = footer_rect {
        let mut footer_style = Style::default();
        if let Some(bg) = ui.chrome_background {
            footer_style = footer_style.bg(bg);
        }
        let line = model.footer_line(footer.width as usize);
        frame.render_widget(Paragraph::new(line).style(footer_style), footer);
    }
    if let (Some(rect), Some(layout)) = (bar_rect, &bar_layout) {
        frame.render_widget(Paragraph::new(layout.line.clone()), rect);
    }
    // The AI panel renders last among the regions; it
    // reports the input cursor's position for the
    // terminal cursor below.
    let ai_cursor = panel_rect.and_then(|rect| model.render_ai_panel(frame, rect));
    // The terminal cursor: in the AI panel's input while
    // the panel is open; in the find bar while that is
    // open; otherwise, while editing, at the buffer
    // cursor when that is inside the content rect.
    if let Some(pos) = ai_cursor {
        frame.set_cursor_position(pos);
    } else if let (Some(rect), Some(layout)) = (bar_rect, &bar_layout) {
        if let Some(col) = layout.cursor_col {
            frame.set_cursor_position((rect.x.saturating_add(col as u16), rect.y));
        }
    } else if let Some((row, col)) = model.cursor_pos {
        if row >= first && row < end && col < content_rect.width {
            frame.set_cursor_position((
                content_rect.x.saturating_add(col),
                content_rect.y + (row - first) as u16,
            ));
        }
    }
    // A rendered-text selection is painted over the
    // finished frame, and its text re-extracted from
    // the same buffer: the buffer is the ground truth
    // of what is on screen, so the highlight and the
    // Ctrl+C copy can never drift apart.
    if let Some(sel) = model.selection {
        let region = match sel.region {
            crate::textsel::SelRegion::Outline => Some(content_rect),
            crate::textsel::SelRegion::Panel => panel_rect,
        };
        if let Some(rect) = region {
            model.selection_text =
                crate::textsel::selection_text(frame.buffer_mut(), &sel, rect);
            crate::textsel::paint_selection(frame.buffer_mut(), &sel, rect);
        }
    }
}

/// What the event drain does after an assistant stream
/// event: keep going, finish, fetch (the NEED loop), or
/// dispatch again (the model was told to answer with
/// what it has).
enum AiFlow {
    Streaming,
    Finished,
    /// A NEED fetch, with the reply's raw NEED line
    /// (for the research log's verbatim record).
    Fetch(ai::Need, Option<String>),
    Again,
}

/// The section at an index path into a section tree.
fn section_at<'a>(sections: &'a [Section], path: &[usize]) -> Option<&'a Section> {
    let mut level = sections;
    let mut current: Option<&Section> = None;
    for &i in path {
        let s = level.get(i)?;
        current = Some(s);
        level = &s.children;
    }
    current
}

/// Word-wrap one source line to `width` cells, preserving
/// it verbatim when it fits (answer code stays readable);
/// an overlong line breaks at its last in-width space, or
/// hard-breaks when there is none.
fn wrap_line(line: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![line.to_string()];
    }
    let mut out = Vec::new();
    let mut rest = line.to_string();
    loop {
        if UnicodeWidthStr::width(rest.as_str()) <= width {
            out.push(rest);
            break;
        }
        let mut acc = 0usize;
        let mut last_space: Option<usize> = None;
        let mut cut = rest.len();
        for (i, ch) in rest.char_indices() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if acc + w > width {
                cut = i;
                break;
            }
            acc += w;
            if ch == ' ' {
                last_space = Some(i);
            }
        }
        let (head, tail) = match last_space.filter(|&sp| sp > 0) {
            Some(sp) => (rest[..sp].to_string(), rest[sp + 1..].to_string()),
            None => (rest[..cut].to_string(), rest[cut..].to_string()),
        };
        out.push(head);
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
    out
}

/// Word-wrap a whole text, source line by source line.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        out.extend(wrap_line(line, width));
    }
    out
}

impl Model {
    /// A right-click at `(column, row)`: when it lands
    /// inside an active outline text selection (and
    /// the panel is closed and the find bar is shut),
    /// ask about the selection — `open_ai_panel`
    /// snapshots it as the target, exactly as pressing
    /// `a` with a selection does. Returns true when it
    /// fired; a right-click anywhere else, or with no
    /// selection, does nothing at all.
    fn ai_ask_from_selection_at(&mut self, column: u16, row: u16) -> bool {
        if self.ai.open || self.search.bar_open {
            return false;
        }
        let Some(sel) = self.selection else {
            return false;
        };
        if sel.region != crate::textsel::SelRegion::Outline {
            return false;
        }
        let Some(rect) = self.selection_region_rect(crate::textsel::SelRegion::Outline)
        else {
            return false;
        };
        if !crate::textsel::contains(&sel, rect, column, row) {
            return false;
        }
        self.open_ai_panel();
        true
    }

    /// The `a` key: open the ask panel — or, when the
    /// config expects a key the environment does not
    /// have, show the setup notice naming the config
    /// file and the variable instead of a broken panel.
    fn open_ai_panel(&mut self) {
        let _ = ai::ensure_template();
        // A fresh load on every open: an ai.toml edit
        // takes effect on the next open. Providers the
        // panel itself added that live in state join the
        // file's list (the file wins name clashes).
        let parsed = ai::AiProviders::load();
        let mut list = parsed.list.clone();
        for added in &self.state_ai.providers {
            if list.iter().any(|p| p.name == added.name) {
                continue;
            }
            list.push(ai::Provider {
                name: added.name.clone(),
                base_url: added.base_url.clone(),
                model: added.model.clone(),
                api_key_env: added.api_key_env.clone(),
            });
        }
        self.ai.providers = list;
        self.ai.system_extra = parsed.system_prompt_extra.clone();
        self.ai.context_policy = parsed.context_policy;
        // The active provider: the remembered choice,
        // else the config's `provider` selector, else
        // the first entry.
        let active = self
            .state_ai
            .provider
            .as_deref()
            .and_then(|n| self.ai.providers.iter().position(|p| p.name == n))
            .or_else(|| {
                parsed
                    .preferred
                    .as_deref()
                    .and_then(|n| self.ai.providers.iter().position(|p| p.name == n))
            })
            .unwrap_or(0);
        self.ai.active_provider = active;
        self.ai_apply_provider();
        self.ai.log_dir_cfg = parsed.log_dir.clone();
        // The selection snapshot, taken once at the
        // open: it is both a fresh conversation's
        // target and the yardstick a selection-
        // triggered reopen is measured against.
        let sel_snapshot = self.selection_target();
        if let Some((new_target, _)) = &sel_snapshot {
            // A selection-triggered open against an
            // existing conversation: the selection
            // reopens the conversation only when it is
            // the SAME selection the conversation was
            // started with (the same merged ranges). A
            // different selection starts a fresh
            // conversation on the new selection — and a
            // stored section or gap target never matches
            // a selection, so it always restarts. (A
            // plain open with no selection never lands
            // here and reopens exactly as before.)
            if !self.ai.history.is_empty() {
                let same = match &self.ai.target {
                    Some(old) if old.selection => {
                        old.ranges() == new_target.ranges()
                    }
                    _ => false,
                };
                if !same {
                    self.clear_ai_conversation();
                }
            }
        }
        if self.ai.history.is_empty() {
            // An active outline selection is the ask
            // target when there is one (snapshotted
            // here, at the open: later selection changes
            // never reach into the conversation); else
            // the cursor's section or gap block.
            let (target, path) =
                sel_snapshot.unwrap_or_else(|| self.ai_target());
            self.ai.target = Some(target);
            self.ai.target_path = path;
        }
        self.ai.open = true;
        self.ai.follow = true;
        self.ai.setup_notice_shown = false;
        // Research logging, when configured, starts
        // (once) here and announces itself with one
        // transcript line per open.
        self.ai_log_ensure();
        if let Some(log) = &self.ai.log {
            let dir = log.session_dir().display().to_string();
            self.ai_notice(format!("research logging on → {dir}"));
        }
        // The panel always opens — a missing key is a
        // notice inside it (and sends refuse), never a
        // locked door: the provider switcher must stay
        // reachable precisely when the configured
        // provider is unusable.
        if let Some(cfg) = self.ai.config.clone() {
            if cfg.wants_key() && ai::resolve_key(&cfg).is_none() {
                self.ai_notice(ai_setup_notice(&cfg));
                self.ai.setup_notice_shown = true;
            }
        }
    }

    /// Resolve the panel's effective config from the
    /// active provider plus the remembered per-provider
    /// model override.
    fn ai_apply_provider(&mut self) {
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let provider = provider.clone();
        let model = self
            .state_ai
            .model_for(&provider.name)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| provider.model.clone());
        self.ai.config = Some(ai::AiConfig {
            provider_name: provider.name.clone(),
            base_url: provider.base_url.clone(),
            model,
            api_key_env: provider.api_key_env.clone(),
            system_prompt_extra: self.ai.system_extra.clone(),
            context_policy: self.ai.context_policy,
        });
    }

    /// Create the research logger when a log
    /// directory is configured (the env var beats
    /// `ai.toml`; see `crate::ailog`) and record the
    /// session's start. Runs at panel open; once a
    /// logger exists it is kept for the whole gev
    /// session. With nothing configured — the default
    /// — this is a no-op and no file is ever created.
    fn ai_log_ensure(&mut self) {
        if self.ai.log.is_some() {
            return;
        }
        let Some(dir) = ailog::resolve_log_dir(self.ai.log_dir_cfg.as_deref()) else {
            return;
        };
        let Some(logger) = ailog::AiLogger::create(&dir) else {
            return;
        };
        // The keys, handed over only so the logger can
        // scrub them out of anything it records.
        for p in &self.ai.providers {
            logger.add_secret(ai::resolve_provider_key(p).as_deref());
        }
        let cfg = self.ai.config.clone().unwrap_or_default();
        logger.add_secret(ai::resolve_key(&cfg).as_deref());
        logger.session_start(serde_json::json!({
            "gev_version": env!("CARGO_PKG_VERSION"),
            "file": {
                "path": self.path,
                "language": self.outline.lang,
            },
            "provider": cfg.provider_name,
            "base_url": cfg.base_url,
            "model": cfg.model,
            "api_key_env": cfg.api_key_env,
            "key_present": ai::resolve_key(&cfg).is_some(),
            "system_prompt_extra": cfg.system_prompt_extra,
            "system_prompt_extra_chars": cfg.system_prompt_extra.chars().count(),
            "context_policy": cfg.context_policy.as_str(),
            "request_params": {
                "stream": true,
                "usage": { "include": true },
                "stream_options": { "include_usage": true },
            },
            "soft_cap_tokens": ai::SOFT_CAP_TOKENS,
            "max_fetch_rounds": ai::MAX_FETCH_ROUNDS,
            "log_dir": dir.display().to_string(),
        }));
        self.ai.log = Some(logger);
    }

    /// Close out the active log turn (a request flow
    /// reached its end): the outcome is the turn's
    /// error when one was seen, else `cap_stopped`
    /// when the fetch cap forced the final answer,
    /// else `answered`.
    fn ai_log_turn_finish(&mut self) {
        let (Some(log), Some(tid)) = (self.ai.log.clone(), self.ai.log_turn.take()) else {
            return;
        };
        let outcome = if self.ai.log_turn_error {
            "error"
        } else if self.ai.log_turn_cap {
            "cap_stopped"
        } else {
            "answered"
        };
        self.ai.log_turn_error = false;
        self.ai.log_turn_cap = false;
        log.turn_end(tid, outcome);
    }

    /// Push a panel-level notice and stick the
    /// transcript to its bottom.
    fn ai_notice(&mut self, text: String) {
        self.ai.entries.push(AiEntry::Notice(text));
        self.ai.follow = true;
    }

    /// Drop the conversation's contents — history,
    /// transcript, target, any in-flight request —
    /// without a word. The panel's config and provider
    /// state stay; only the conversation goes.
    fn clear_ai_conversation(&mut self) {
        // A conversation dropped mid-turn closes its
        // log turn as cancelled; the in-flight
        // request's own end is claimed by its worker
        // when it notices the cancellation.
        if let (Some(log), Some(tid)) = (self.ai.log.clone(), self.ai.log_turn.take()) {
            log.turn_end(tid, "cancelled");
        }
        if let Some(c) = &self.ai.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.ai.rx = None;
        self.ai.cancel = None;
        self.ai.history.clear();
        self.ai.entries.clear();
        self.ai.target = None;
        self.ai.target_path = None;
        self.ai.fetch_rounds = 0;
        self.ai.must_answer = false;
        self.ai.cap_warned = false;
        self.ai.thinking_entry = None;
        self.ai.answer_entry = None;
        self.ai.dropdown = None;
        self.ai.form = None;
    }

    /// Reset the AI conversation (a reload adopted a
    /// changed file: the conversation's context
    /// describes the old text). An in-flight request is
    /// cancelled; the panel, if open, keeps a notice.
    fn reset_ai_conversation(&mut self) {
        let had = !self.ai.history.is_empty() || !self.ai.entries.is_empty();
        self.clear_ai_conversation();
        if had && self.ai.open {
            self.ai.entries.push(AiEntry::Notice(
                "the file changed on disk — conversation reset".to_string(),
            ));
        }
    }

    /// The section at an index path in the active view's
    /// tree, as a breadcrumb (`file › parent › title`).
    fn breadcrumb(&self, path: &[usize]) -> String {
        let file = std::path::Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone());
        let mut parts = vec![file];
        let mut level = self.active_sections();
        for &i in path {
            match level.get(i) {
                Some(s) => {
                    parts.push(ai::section_title(s));
                    level = &s.children;
                }
                None => break,
            }
        }
        parts.join(" › ")
    }

    /// The contiguous root-level block of uncovered
    /// lines containing `line_no` (1-based): bounded by
    /// the neighbouring top-level sections and the
    /// file's ends.
    fn gap_block(&self, line_no: usize) -> (usize, usize) {
        let mut start = 1usize;
        for s in self.active_sections() {
            if line_no < s.start_line {
                return (start, s.start_line.saturating_sub(1).max(start));
            }
            if line_no <= s.end_line {
                return (s.start_line, s.end_line);
            }
            start = s.end_line + 1;
        }
        (start, self.lines.len().max(1))
    }

    /// Source lines `a..=b` (1-based, clamped) joined.
    fn source_lines(&self, a: usize, b: usize) -> String {
        let a = a.max(1);
        let b = b.min(self.lines.len());
        if a > b || self.lines.is_empty() {
            return String::new();
        }
        self.lines[a - 1..b].join("\n")
    }

    /// The ask target at the cursor: the section whose
    /// header or body row is selected, or the gap block
    /// when a root line is selected. The file header (or
    /// anything else) targets the first top-level
    /// section, or the whole file as a gap when the
    /// outline is empty.
    fn ai_target(&self) -> (ai::Target, Option<Path>) {
        let sections = self.active_sections();
        let kind = self.rows.get(self.selected).map(|r| &r.kind);
        let path: Option<Path> = match kind {
            Some(RowKind::Section { head, .. }) => Some(head.clone()),
            Some(RowKind::Body { owner, .. }) => Some(owner.clone()),
            Some(RowKind::RootLine { .. }) => None,
            _ if !sections.is_empty() => Some(vec![0]),
            _ => None,
        };
        if let Some(p) = &path {
            if let Some(s) = section_at(sections, p) {
                let (a, b) = (s.start_line, s.end_line.max(s.start_line));
                let source = self.source_lines(a, b);
                return (
                    ai::Target {
                        title: ai::section_title(s),
                        breadcrumb: self.breadcrumb(p),
                        start_line: a,
                        end_line: b,
                        blocks: vec![ai::TargetBlock {
                            start_line: a,
                            end_line: b,
                            source: source.clone(),
                        }],
                        source,
                        gap: false,
                        selection: false,
                        container: None,
                    },
                    Some(p.clone()),
                );
            }
        }
        let line_no = match kind {
            Some(RowKind::RootLine { line_no }) => *line_no,
            _ => 1,
        };
        let (a, b) = self.gap_block(line_no);
        let file = std::path::Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone());
        let source = self.source_lines(a, b);
        (
            ai::Target {
                title: "gap block".to_string(),
                breadcrumb: file,
                start_line: a,
                end_line: b,
                blocks: vec![ai::TargetBlock {
                    start_line: a,
                    end_line: b,
                    source: source.clone(),
                }],
                source,
                gap: true,
                selection: false,
                container: None,
            },
            None,
        )
    }

    /// Expand the active outline text selection to
    /// whole source lines: each covered rendered row
    /// contributes its source line(s) — a body or root
    /// row its own line; a section header its own line
    /// when the section is expanded, and the section's
    /// FULL range when folded (the header stands for
    /// the whole section then — selecting it asks about
    /// the section). The per-row ranges merge into one
    /// block per contiguous run of source (see
    /// `ai::merge_ranges`); rows with no source line
    /// (the file header) contribute nothing.
    fn selection_ranges(
        &self,
        sel: &crate::textsel::TextSelection,
    ) -> Vec<(usize, usize)> {
        let Some(rect) = self.selection_region_rect(crate::textsel::SelRegion::Outline)
        else {
            return Vec::new();
        };
        let first = self.first_rendered_index();
        let sections = self.active_sections();
        let mut raw = Vec::new();
        for screen_row in crate::textsel::covered_rows(sel, rect) {
            let idx = first + (screen_row - rect.y) as usize;
            let Some(row) = self.rows.get(idx) else {
                continue;
            };
            match &row.kind {
                RowKind::Body { line_no, .. } | RowKind::RootLine { line_no } => {
                    raw.push((*line_no, *line_no));
                }
                RowKind::Section { head, .. } => {
                    if let Some(s) = section_at(sections, head) {
                        if self.expanded.contains(head) {
                            raw.push((s.start_line, s.start_line));
                        } else {
                            raw.push((s.start_line, s.end_line.max(s.start_line)));
                        }
                    }
                }
                _ => {}
            }
        }
        ai::merge_ranges(raw)
    }

    /// The deepest section of the active tree whose
    /// range covers the whole span `start..=end`, as an
    /// index path — the selection's container, when the
    /// selection sits inside one section.
    fn containing_section_path(&self, start: usize, end: usize) -> Option<Path> {
        fn walk(
            sections: &[Section],
            start: usize,
            end: usize,
            path: &mut Vec<usize>,
            best: &mut Option<Vec<usize>>,
        ) {
            for (i, s) in sections.iter().enumerate() {
                if s.start_line <= start && end <= s.end_line.max(s.start_line) {
                    path.push(i);
                    *best = Some(path.clone());
                    walk(&s.children, start, end, path, best);
                    path.pop();
                }
            }
        }
        let mut best = None;
        walk(
            self.active_sections(),
            start,
            end,
            &mut Vec::new(),
            &mut best,
        );
        best
    }

    /// The ask target for the active outline text
    /// selection, when there is one: the selection
    /// snapshotted as source ranges (see
    /// `selection_ranges`), with the containing
    /// section — when the whole span sits inside one —
    /// as its outline marker and its `(in …)` name.
    /// `None` when no outline selection is active or it
    /// covers no source lines.
    fn selection_target(&self) -> Option<(ai::Target, Option<Path>)> {
        let sel = self.selection?;
        if sel.region != crate::textsel::SelRegion::Outline {
            return None;
        }
        let ranges = self.selection_ranges(&sel);
        if ranges.is_empty() {
            return None;
        }
        let blocks: Vec<ai::TargetBlock> = ranges
            .iter()
            .map(|&(a, b)| ai::TargetBlock {
                start_line: a,
                end_line: b,
                source: self.source_lines(a, b),
            })
            .collect();
        let source = blocks
            .iter()
            .map(|b| b.source.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let start = ranges.first().unwrap().0;
        let end = ranges.last().unwrap().1;
        let container_path = self.containing_section_path(start, end);
        let container = container_path.as_ref().and_then(|p| {
            let display = self
                .breadcrumb(p)
                .split(" › ")
                .skip(1)
                .collect::<Vec<_>>()
                .join(" > ");
            if display.is_empty() {
                None
            } else {
                Some(display)
            }
        });
        let breadcrumb = match &container_path {
            Some(p) => self.breadcrumb(p),
            None => std::path::Path::new(&self.path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.clone()),
        };
        Some((
            ai::Target {
                title: "selection".to_string(),
                breadcrumb,
                start_line: start,
                end_line: end,
                blocks,
                source,
                gap: false,
                selection: true,
                container,
            },
            container_path,
        ))
    }

    /// The default question an empty input asks: a
    /// selection asks about its lines; under the
    /// `view` policy — no target at all — it asks
    /// about the file; any other target asks about
    /// its section.
    fn ai_default_question(&self) -> &'static str {
        match &self.ai.target {
            Some(t) if t.selection => "Explain these lines.",
            _ => match self.ai.config.as_ref().map(|c| c.context_policy) {
                Some(ai::ContextPolicy::View) => "Explain this file.",
                _ => "Explain this section.",
            },
        }
    }

    /// The folded policy's view of the file, built from
    /// the ACTIVE view's row model (the structure view
    /// or the comments view — whichever is on screen):
    /// one line per row of the whole folded document —
    /// never the scroll viewport, never width-clipped —
    /// in the outline context's style: a section row is
    /// its `{start}-{end}  {title}` line indented by
    /// depth, a source row its line number and text.
    /// Indents follow the viewer's own: a header sits
    /// at its display depth minus one (so a top-level
    /// section's line is byte-identical to its
    /// `outline_context` line), a body row one level
    /// deeper than its owner's header. Returns the
    /// text (newline-terminated, like
    /// `outline_context`) and the set of source lines
    /// the rows make visible: every body/root row's own
    /// line, and every section header row's start line
    /// (the header stands on that line).
    fn ai_view_text(&self) -> (String, std::collections::HashSet<usize>) {
        let sections = self.active_sections();
        // Each section's display depth (1-based, as the
        // row model carries it), keyed by head path: a
        // body row's owner header is always in the same
        // row list, and the path alone cannot recover
        // the display depth (chain links consume a path
        // element but no display level).
        let depths: std::collections::HashMap<&Path, usize> = self
            .rows
            .iter()
            .filter_map(|r| match &r.kind {
                RowKind::Section { head, depth } => Some((head, *depth)),
                _ => None,
            })
            .collect();
        let mut out = String::new();
        let mut visible = std::collections::HashSet::new();
        for row in &self.rows {
            match &row.kind {
                RowKind::FileHeader => {
                    out.push_str(&row.text);
                    out.push('\n');
                }
                RowKind::Section { head, depth } => {
                    if let Some(s) = section_at(sections, head) {
                        visible.insert(s.start_line);
                        out.push_str("    ");
                        for _ in 1..*depth {
                            out.push_str("  ");
                        }
                        out.push_str(&format!(
                            "{}-{}  {}\n",
                            s.start_line,
                            s.end_line,
                            ai::section_title(s)
                        ));
                    }
                }
                RowKind::Body { line_no, owner } => {
                    visible.insert(*line_no);
                    out.push_str("    ");
                    out.push_str(&line_no.to_string());
                    out.push_str("  ");
                    let owner_depth = depths
                        .get(owner)
                        .copied()
                        .unwrap_or(owner.len());
                    for _ in 0..owner_depth {
                        out.push_str("  ");
                    }
                    out.push_str(
                        self.lines
                            .get(line_no.saturating_sub(1))
                            .map(String::as_str)
                            .unwrap_or(""),
                    );
                    out.push('\n');
                }
                RowKind::RootLine { line_no } => {
                    visible.insert(*line_no);
                    out.push_str(&format!(
                        "    {}  {}\n",
                        line_no,
                        self.lines
                            .get(line_no.saturating_sub(1))
                            .map(String::as_str)
                            .unwrap_or("")
                    ));
                }
                RowKind::Edit { .. } => {
                    // The ask panel is a view-mode
                    // surface; an edit row carries no
                    // source line of its own — pass its
                    // text through bare.
                    out.push_str(&row.text);
                    out.push('\n');
                }
            }
        }
        (out, visible)
    }

    /// Whether the cursor sits on the file-header row:
    /// under the folded policy that row's target is the
    /// file itself, not the first section (the header
    /// is not reachable by ordinary navigation — the
    /// case is defensive, and `ai_target` maps it to
    /// the first section for the `full` policy).
    fn ai_cursor_on_file_header(&self) -> bool {
        matches!(
            self.rows.get(self.selected).map(|r| &r.kind),
            Some(RowKind::FileHeader)
        )
    }

    /// The file's base name, as the breadcrumb builds
    /// it.
    fn ai_file_name(&self) -> String {
        std::path::Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }

    /// The first user message under the `folded`
    /// policy (see `ai::folded_context_message`): the
    /// current folded view, the target named as a
    /// reference, and — for a selection target only —
    /// the selected lines the view does not already
    /// show. A cursor target never attaches source:
    /// not when its section is collapsed, and not when
    /// it is expanded either (its lines are the view's
    /// already). A cursor on the file-header row
    /// targets the file itself.
    /// A selection target's `Target:` description and
    /// attached blocks under the view-based policies
    /// (`folded` and `view` render a selection ask
    /// identically): the description names the
    /// selection's ranges with the dedupe note, and the
    /// blocks are the selected lines the view does not
    /// already show.
    fn ai_selection_desc_attached(
        &self,
        target: &ai::Target,
        visible: &std::collections::HashSet<usize>,
    ) -> (String, Vec<ai::TargetBlock>) {
        let kept = ai::subtract_visible(&target.ranges(), visible);
        let attached: Vec<ai::TargetBlock> = kept
            .iter()
            .map(|&(a, b)| ai::TargetBlock {
                start_line: a,
                end_line: b,
                source: self.source_lines(a, b),
            })
            .collect();
        let attached_lines: usize = kept.iter().map(|&(a, b)| b - a + 1).sum();
        let total = target.total_lines();
        let base = match &target.container {
            Some(c) => format!(
                "selection, lines {}-{} (in {})",
                target.start_line, target.end_line, c
            ),
            None => format!(
                "selection, lines {}-{}",
                target.start_line, target.end_line
            ),
        };
        let desc = if attached.is_empty() {
            format!(
                "{base} — every selected line is visible in the view above; no source is attached"
            )
        } else if attached_lines < total {
            format!(
                "{base} — {attached_lines} of {total} selected lines are attached below; the rest are visible in the view above"
            )
        } else {
            base
        };
        (desc, attached)
    }

    fn ai_folded_first_message(&self, target: &ai::Target, question: &str) -> String {
        let (view, visible) = self.ai_view_text();
        let (desc, attached): (String, Vec<ai::TargetBlock>) = if target.selection {
            self.ai_selection_desc_attached(target, &visible)
        } else if self.ai_cursor_on_file_header() {
            (
                format!(
                    "{} (the whole file, {} lines) — reference only: no source is attached",
                    self.ai_file_name(),
                    self.lines.len()
                ),
                Vec::new(),
            )
        } else {
            let base = if target.gap {
                format!(
                    "lines {}-{} (code outside any section)",
                    target.start_line, target.end_line
                )
            } else {
                format!(
                    "{} (lines {}-{})",
                    target.breadcrumb, target.start_line, target.end_line
                )
            };
            let all_visible = target.start_line <= target.end_line
                && (target.start_line..=target.end_line).all(|n| visible.contains(&n));
            let desc = if all_visible {
                format!(
                    "{base} — reference only: its source is not attached. It is visible in the view above"
                )
            } else {
                format!("{base} — reference only: its source is not attached")
            };
            (desc, Vec::new())
        };
        ai::folded_context_message(
            &self.path,
            &self.outline.lang,
            &view,
            &desc,
            &attached,
            question,
        )
    }

    /// The first user message under the `view` policy:
    /// the current folded view and the question — the
    /// cursor has no say in it. Without a selection
    /// there is no `Target:` line, no cursor reference
    /// and no attached source: the question concerns
    /// the document as a whole, wherever the cursor
    /// happens to sit. A selection target renders
    /// exactly as under the `folded` policy (its
    /// `Target:` line plus the selected lines the view
    /// does not already show).
    fn ai_view_first_message(
        &self,
        target: Option<&ai::Target>,
        question: &str,
    ) -> String {
        let (view, visible) = self.ai_view_text();
        match target {
            Some(t) if t.selection => {
                let (desc, attached) = self.ai_selection_desc_attached(t, &visible);
                ai::folded_context_message(
                    &self.path,
                    &self.outline.lang,
                    &view,
                    &desc,
                    &attached,
                    question,
                )
            }
            _ => ai::view_context_message(&self.path, &self.outline.lang, &view, question),
        }
    }

    /// The folded policy's first-turn preview line: the
    /// policy, the view's row count, the target as a
    /// reference (or the selection with its post-dedupe
    /// attach count), and the send.
    /// The view-based policies' selection preview
    /// segment (`folded` and `view` phrase a selection
    /// ask identically): the view's row count, the
    /// selection's span, and its post-dedupe attach
    /// count.
    fn ai_selection_preview(
        &self,
        rows: usize,
        t: &ai::Target,
        est: usize,
        cfg: &ai::AiConfig,
    ) -> String {
        let (_, visible) = self.ai_view_text();
        let kept = ai::subtract_visible(&t.ranges(), &visible);
        let attached: usize = kept.iter().map(|&(a, b)| b - a + 1).sum();
        format!(
            "folded view · {} rows · selection · lines {}–{} · {} of {} lines attached · {} tokens → {} @ {}",
            rows,
            t.start_line,
            t.end_line,
            attached,
            t.total_lines(),
            ai::fmt_tokens(est),
            cfg.model,
            cfg.host()
        )
    }

    fn ai_folded_preview(&self, est: usize, cfg: &ai::AiConfig) -> String {
        let rows = self.rows.len();
        match &self.ai.target {
            Some(t) if t.selection => self.ai_selection_preview(rows, t, est, cfg),
            Some(t) => {
                let phrase = if self.ai_cursor_on_file_header() {
                    format!("file {}", self.ai_file_name())
                } else {
                    ai::preview_target(t)
                };
                format!(
                    "folded view · {} rows · target: {} (reference only) · {} tokens → {} @ {}",
                    rows,
                    phrase,
                    ai::fmt_tokens(est),
                    cfg.model,
                    cfg.host()
                )
            }
            None => format!(
                "folded view · {} rows · {} tokens → {} @ {}",
                rows,
                ai::fmt_tokens(est),
                cfg.model,
                cfg.host()
            ),
        }
    }

    /// The view policy's first-turn preview line: the
    /// view and the send, with no target segment — the
    /// cursor does not figure in it. A selection target
    /// carries the same selection segment as the
    /// folded policy's preview.
    fn ai_view_preview(&self, est: usize, cfg: &ai::AiConfig) -> String {
        let rows = self.rows.len();
        match &self.ai.target {
            Some(t) if t.selection => self.ai_selection_preview(rows, t, est, cfg),
            _ => format!(
                "folded view · {} rows · {} tokens → {} @ {}",
                rows,
                ai::fmt_tokens(est),
                cfg.model,
                cfg.host()
            ),
        }
    }

    /// The full message list a send of `question` would
    /// produce: system + history + the new user message
    /// (the context block on the first turn, the bare
    /// question afterwards). The first turn's context
    /// follows the effective config's context policy:
    /// `full` is the original outline-plus-source
    /// assembly; `folded` sends the current folded
    /// view with the cursor target as a reference (see
    /// `ai_folded_first_message`); `view` sends the
    /// folded view alone, with no cursor target at all
    /// (see `ai_view_first_message`).
    fn ai_pending_messages(&self, question: &str) -> Vec<ai::ChatMessage> {
        let Some(cfg) = &self.ai.config else {
            return Vec::new();
        };
        let mut messages = vec![ai::ChatMessage::system(ai::system_content(cfg))];
        messages.extend(self.ai.history.iter().cloned());
        if self.ai.history.is_empty() {
            if let Some(t) = &self.ai.target {
                let first = match cfg.context_policy {
                    ai::ContextPolicy::Full => {
                        let outline = ai::outline_context(
                            self.active_sections(),
                            self.ai.target_path.as_deref(),
                        );
                        ai::context_message(
                            &self.path,
                            &self.outline.lang,
                            &outline,
                            t,
                            question,
                        )
                    }
                    ai::ContextPolicy::Folded => self.ai_folded_first_message(t, question),
                    ai::ContextPolicy::View => self.ai_view_first_message(Some(t), question),
                };
                messages.push(ai::ChatMessage::user(first));
            } else if cfg.context_policy == ai::ContextPolicy::View {
                // No target at all: under the view
                // policy the question still goes out,
                // with the view alone.
                messages.push(ai::ChatMessage::user(
                    self.ai_view_first_message(None, question),
                ));
            }
        } else {
            messages.push(ai::ChatMessage::user(question.to_string()));
        }
        messages
    }

    /// The muted preview line above the panel input:
    /// the target and the send, or the streaming state.
    fn ai_preview(&self) -> String {
        let Some(cfg) = &self.ai.config else {
            return String::new();
        };
        if self.ai.streaming() {
            return format!("asking {} @ {}…", cfg.model, cfg.host());
        }
        if cfg.wants_key() && ai::resolve_key(cfg).is_none() {
            return format!(
                "{} · key not set — set {} in your shell, or Ctrl+P to switch provider",
                cfg.provider_name, cfg.api_key_env
            );
        }
        if cfg.model.trim().is_empty() {
            return format!(
                "{} · no model chosen — Ctrl+P to pick one",
                cfg.provider_name
            );
        }
        let typed = self.ai.input.trim();
        let question = if typed.is_empty() {
            self.ai_default_question()
        } else {
            typed
        };
        let est = ai::est_messages_tokens(&self.ai_pending_messages(question));
        let base = if self.ai.history.is_empty() {
            match cfg.context_policy {
                ai::ContextPolicy::View => self.ai_view_preview(est, cfg),
                ai::ContextPolicy::Folded => self.ai_folded_preview(est, cfg),
                ai::ContextPolicy::Full => match &self.ai.target {
                    Some(t) if t.selection => format!(
                        "selection · lines {}–{} · {} lines · {} tokens → {} @ {}",
                        t.start_line,
                        t.end_line,
                        t.total_lines(),
                        ai::fmt_tokens(est),
                        cfg.model,
                        cfg.host()
                    ),
                    Some(t) => format!(
                        "{} · lines {}–{} · {} tokens → {} @ {}",
                        ai::preview_target(t),
                        t.start_line,
                        t.end_line,
                        ai::fmt_tokens(est),
                        cfg.model,
                        cfg.host()
                    ),
                    None => format!(
                        "{} tokens → {} @ {}",
                        ai::fmt_tokens(est),
                        cfg.model,
                        cfg.host()
                    ),
                },
            }
        } else {
            format!(
                "follow-up · {} tokens → {} @ {}",
                ai::fmt_tokens(est),
                cfg.model,
                cfg.host()
            )
        };
        if est > ai::SOFT_CAP_TOKENS {
            if self.ai.cap_warned {
                format!("{base} · over the ~8k soft cap — Enter again to send anyway")
            } else {
                format!("{base} · over the ~8k soft cap")
            }
        } else {
            base
        }
    }

    /// Send the input's question (Enter in the panel).
    /// Over the soft cap, the first Enter only arms the
    /// warning the preview line shows; the second sends.
    fn ai_send(&mut self) {
        if self.ai.streaming() || self.ai.config.is_none() {
            return;
        }
        // The panel opens even when the active provider
        // is unusable; sending is where that refuses.
        let cfg = self.ai.config.clone().unwrap_or_default();
        if cfg.wants_key() && ai::resolve_key(&cfg).is_none() {
            self.ai_notice(ai_setup_notice(&cfg));
            return;
        }
        if cfg.model.trim().is_empty() {
            self.ai_notice(format!(
                "no model chosen for {} — press Ctrl+P and pick one",
                cfg.provider_name
            ));
            return;
        }
        // A reset (reload) may have cleared the target
        // while the panel stayed open: recapture it for
        // the fresh conversation.
        if self.ai.history.is_empty() && self.ai.target.is_none() {
            let (target, path) = self
                .selection_target()
                .unwrap_or_else(|| self.ai_target());
            self.ai.target = Some(target);
            self.ai.target_path = path;
        }
        let typed = self.ai.input.trim().to_string();
        let question = if typed.is_empty() {
            self.ai_default_question().to_string()
        } else {
            typed
        };
        let messages = self.ai_pending_messages(&question);
        let est = ai::est_messages_tokens(&messages);
        if est > ai::SOFT_CAP_TOKENS && !self.ai.cap_warned {
            self.ai.cap_warned = true;
            return;
        }
        self.ai.cap_warned = false;
        // The send is committed: the log turn starts
        // here, before the first request goes out.
        if let Some(log) = &self.ai.log {
            self.ai.log_turn_seq += 1;
            let tid = self.ai.log_turn_seq;
            self.ai.log_turn = Some(tid);
            self.ai.log_req_seq = 0;
            self.ai.log_ret_seq = 0;
            self.ai.log_turn_error = false;
            self.ai.log_turn_cap = false;
            // Under the view policy a non-selection ask
            // has no target at all: the log records it
            // as a document ask (no ranges, no
            // breadcrumb), whatever the cursor snapshot
            // holds.
            let untargeted = cfg.context_policy == ai::ContextPolicy::View
                && !matches!(&self.ai.target, Some(t) if t.selection);
            let info = if untargeted {
                ailog::TargetInfo {
                    kind: "document",
                    ranges: Vec::new(),
                    breadcrumb: String::new(),
                }
            } else {
                match &self.ai.target {
                    Some(t) => ailog::TargetInfo {
                        kind: if t.selection {
                            "selection"
                        } else if t.gap {
                            "gap"
                        } else {
                            "section"
                        },
                        ranges: t.ranges(),
                        breadcrumb: t.breadcrumb.clone(),
                    },
                    None => ailog::TargetInfo {
                        kind: "section",
                        ranges: Vec::new(),
                        breadcrumb: String::new(),
                    },
                }
            };
            log.turn_start(tid, &question, &info);
        }
        if let Some(last) = messages.last() {
            self.ai.history.push(last.clone());
        }
        self.ai.entries.push(AiEntry::Question(question));
        self.ai.input.clear();
        self.ai.input_cursor = 0;
        self.ai.fetch_rounds = 0;
        self.ai.must_answer = false;
        self.ai.follow = true;
        self.ai_dispatch();
    }

    /// Dispatch the request for the current history on
    /// a worker thread (see `crate::ai::spawn_request`).
    fn ai_dispatch(&mut self) {
        let Some(cfg) = self.ai.config.clone() else {
            return;
        };
        let key = ai::resolve_key(&cfg);
        let mut messages = vec![ai::ChatMessage::system(ai::system_content(&cfg))];
        messages.extend(self.ai.history.iter().cloned());
        // The body is built once, here: the research
        // logger records these exact bytes and the
        // worker sends them verbatim, so the record
        // and the wire cannot drift apart.
        let body = ai::request_body_bytes(&cfg, &messages);
        let trace = match (self.ai.log.clone(), self.ai.log_turn) {
            (Some(log), Some(tid)) => {
                self.ai.log_req_seq += 1;
                let rid = self.ai.log_req_seq;
                log.add_secret(key.as_deref());
                log.request_start(tid, rid, &body, &cfg.provider_name, &cfg.model, &cfg.base_url);
                Some(ailog::RequestTrace {
                    logger: log,
                    turn_id: tid,
                    request_id: rid,
                })
            }
            _ => None,
        };
        self.ai.log_req_started = Some(Instant::now());
        self.ai.log_first_event = None;
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        ai::spawn_request_traced(cfg, key, body, tx, cancel.clone(), trace);
        self.ai.rx = Some(rx);
        self.ai.cancel = Some(cancel);
        self.ai.thinking_entry = None;
        self.ai.answer_entry = None;
    }

    /// Start a `GET /models` fetch for the active
    /// provider, unless this session already has its
    /// list (or one is in flight).
    fn ai_fetch_models(&mut self) {
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let provider = provider.clone();
        if self.ai.models_cache.iter().any(|(n, _)| n == &provider.name) {
            return;
        }
        if self.ai.models_for.as_deref() == Some(provider.name.as_str()) {
            return;
        }
        let key = ai::resolve_provider_key(&provider);
        let (tx, rx) = std::sync::mpsc::channel();
        ai::spawn_models(provider.base_url.clone(), key, tx);
        self.ai.models_rx = Some(rx);
        self.ai.models_for = Some(provider.name);
    }

    /// Drain a finished model-list fetch into the
    /// session cache (called on every event-loop
    /// iteration, streaming or not).
    fn poll_ai_models(&mut self) {
        let Some(rx) = self.ai.models_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                if let Some(name) = self.ai.models_for.take() {
                    self.ai.models_cache.push((name, result));
                }
                self.ai_dropdown_clamp();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.ai.models_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if let Some(name) = self.ai.models_for.take() {
                    self.ai.models_cache.push((
                        name,
                        Err("the model list request ended unexpectedly".to_string()),
                    ));
                }
                self.ai_dropdown_clamp();
            }
        }
    }

    /// The active provider's fetched model list, when
    /// the fetch succeeded.
    fn ai_models_ok(&self) -> Option<&Vec<ai::ModelInfo>> {
        let provider = self.ai.providers.get(self.ai.active_provider)?;
        match self.ai.models_cache.iter().find(|(n, _)| n == &provider.name) {
            Some((_, Ok(list))) => Some(list),
            _ => None,
        }
    }

    /// The active provider's fetch error, when it
    /// failed.
    fn ai_models_err(&self) -> Option<&str> {
        let provider = self.ai.providers.get(self.ai.active_provider)?;
        match self.ai.models_cache.iter().find(|(n, _)| n == &provider.name) {
            Some((_, Err(e))) => Some(e.as_str()),
            _ => None,
        }
    }

    /// The dropdown's selectable rows, in display
    /// order: every provider, the add-provider row,
    /// then the active provider's models that match
    /// the filter (the filter never hides a provider).
    /// A failed fetch contributes the current model as
    /// the only model row; a pending one contributes
    /// none.
    fn dropdown_items(&self) -> Vec<DropItem> {
        let mut items: Vec<DropItem> = (0..self.ai.providers.len())
            .map(DropItem::Provider)
            .collect();
        items.push(DropItem::AddProvider);
        if let Some(models) = self.ai_models_ok() {
            let filter = self
                .ai
                .dropdown
                .as_ref()
                .map(|d| d.filter.to_lowercase())
                .unwrap_or_default();
            for (i, m) in models.iter().enumerate() {
                if filter.is_empty() || m.id.to_lowercase().contains(&filter) {
                    items.push(DropItem::Model(i));
                }
            }
        } else if self.ai_models_err().is_some() {
            items.push(DropItem::CurrentModel);
        }
        items
    }

    /// Keep the dropdown's selection inside its item
    /// list (the list moves under it: filters, fetches,
    /// provider switches).
    fn ai_dropdown_clamp(&mut self) {
        let len = self.dropdown_items().len();
        if let Some(d) = &mut self.ai.dropdown {
            d.selected = if len == 0 {
                0
            } else {
                d.selected.min(len - 1)
            };
        }
    }

    /// Open or close the switcher dropdown (the panel
    /// chip's click and Ctrl+P both land here). While a
    /// request streams, switching is disabled — the
    /// status line says why.
    fn ai_toggle_dropdown(&mut self) {
        if self.ai.form.is_some() {
            return;
        }
        if self.ai.dropdown.is_some() {
            self.ai.dropdown = None;
            return;
        }
        if self.ai.streaming() {
            self.status = Some(
                "model switching is disabled while a request is streaming — Esc cancels it"
                    .to_string(),
            );
            return;
        }
        self.ai.dropdown = Some(AiDropdown {
            filter: String::new(),
            selected: self.ai.active_provider,
        });
        self.ai_fetch_models();
    }

    /// Switch the active provider: persist the choice,
    /// re-resolve the config, and load its models (the
    /// dropdown stays open on the provider's row).
    fn ai_switch_provider(&mut self, idx: usize) {
        if idx >= self.ai.providers.len() {
            return;
        }
        self.ai.active_provider = idx;
        let name = self.ai.providers[idx].name.clone();
        self.state_ai.provider = Some(name.clone());
        self.persist_state();
        self.ai_apply_provider();
        self.ai_fetch_models();
        if let Some(d) = &mut self.ai.dropdown {
            d.selected = idx;
        }
        if let Some(cfg) = self.ai.config.clone() {
            if cfg.wants_key() && ai::resolve_key(&cfg).is_none() {
                self.ai_notice(format!(
                    "{name}: key not set — set {} in your shell",
                    cfg.api_key_env
                ));
            } else if cfg.model.trim().is_empty() {
                self.ai_notice(format!(
                    "{name}: no model chosen yet — pick one below"
                ));
            }
        }
    }

    /// Pick a model for the active provider: the choice
    /// is remembered per provider in state (it beats
    /// `ai.toml`'s model until changed) and the
    /// dropdown closes.
    fn ai_pick_model(&mut self, model_idx: usize) {
        let Some(models) = self.ai_models_ok() else {
            return;
        };
        let Some(info) = models.get(model_idx) else {
            return;
        };
        let id = info.id.clone();
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let name = provider.name.clone();
        self.state_ai.set_model(&name, &id);
        self.persist_state();
        self.ai_apply_provider();
        self.ai.dropdown = None;
        self.ai_notice(format!("model switched to {id} ({name})"));
    }

    /// Keys while the switcher dropdown is open: it
    /// owns them all.
    fn handle_dropdown_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.ai.dropdown = None,
            KeyCode::Char('p' | 'P') if ctrl => self.ai.dropdown = None,
            KeyCode::Up => {
                if let Some(d) = &mut self.ai.dropdown {
                    d.selected = d.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                let len = self.dropdown_items().len();
                if let Some(d) = &mut self.ai.dropdown {
                    d.selected = (d.selected + 1).min(len.saturating_sub(1));
                }
            }
            KeyCode::Enter => {
                let items = self.dropdown_items();
                let selected = self.ai.dropdown.as_ref().map(|d| d.selected);
                match selected.and_then(|s| items.get(s).copied()) {
                    Some(DropItem::Provider(i)) => self.ai_switch_provider(i),
                    Some(DropItem::AddProvider) => {
                        self.ai.dropdown = None;
                        self.ai.form = Some(ProviderForm {
                            fields: [String::new(), String::new(), String::new(), String::new()],
                            field: 0,
                            cursor: 0,
                            error: None,
                        });
                    }
                    Some(DropItem::Model(i)) => self.ai_pick_model(i),
                    Some(DropItem::CurrentModel) => self.ai.dropdown = None,
                    None => {}
                }
            }
            KeyCode::Backspace => {
                if let Some(d) = &mut self.ai.dropdown {
                    d.filter.pop();
                }
                self.ai_dropdown_refilter_select();
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(d) = &mut self.ai.dropdown {
                    d.filter.push(c);
                }
                self.ai_dropdown_refilter_select();
            }
            _ => {}
        }
        false
    }

    /// After a filter edit, land the selection on the
    /// first model row (or the first row at all): the
    /// row it was on may have been filtered away.
    fn ai_dropdown_refilter_select(&mut self) {
        let items = self.dropdown_items();
        let first_model = items
            .iter()
            .position(|i| matches!(i, DropItem::Model(_)))
            .unwrap_or(0);
        if let Some(d) = &mut self.ai.dropdown {
            d.selected = first_model.min(items.len().saturating_sub(1));
        }
    }

    /// Keys while the add-provider form is open: it
    /// owns them all.
    fn handle_form_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.ai.form = None,
            KeyCode::Tab => self.ai_form_step(1),
            KeyCode::BackTab => self.ai_form_step(-1),
            KeyCode::Enter => {
                let last = self
                    .ai
                    .form
                    .as_ref()
                    .is_some_and(|f| f.field == 3);
                if last {
                    self.ai_form_confirm();
                } else {
                    self.ai_form_step(1);
                }
            }
            KeyCode::Backspace => self.ai_form_delete(-1),
            KeyCode::Delete => self.ai_form_delete(1),
            KeyCode::Left => {
                if let Some(f) = &mut self.ai.form {
                    f.cursor = f.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if let Some(f) = &mut self.ai.form {
                    let n = f.fields[f.field].chars().count();
                    f.cursor = (f.cursor + 1).min(n);
                }
            }
            KeyCode::Home => {
                if let Some(f) = &mut self.ai.form {
                    f.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(f) = &mut self.ai.form {
                    f.cursor = f.fields[f.field].chars().count();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(f) = &mut self.ai.form {
                    f.error = None;
                    let pos = f.cursor;
                    let text = &mut f.fields[f.field];
                    let byte = text
                        .char_indices()
                        .nth(pos)
                        .map(|(b, _)| b)
                        .unwrap_or(text.len());
                    text.insert(byte, c);
                    f.cursor = pos + 1;
                }
            }
            _ => {}
        }
        false
    }

    /// Move the form's focus by one field (wrapping),
    /// landing the cursor at the field's end.
    fn ai_form_step(&mut self, delta: i32) {
        if let Some(f) = &mut self.ai.form {
            let next = (f.field as i32 + delta).rem_euclid(4);
            f.field = next as usize;
            f.cursor = f.fields[f.field].chars().count();
        }
    }

    /// Delete one char before (`dir < 0`) or after the
    /// form cursor in the focused field.
    fn ai_form_delete(&mut self, dir: i32) {
        if let Some(f) = &mut self.ai.form {
            f.error = None;
            let pos = if dir < 0 {
                if f.cursor == 0 {
                    return;
                }
                f.cursor - 1
            } else {
                f.cursor
            };
            let text = &mut f.fields[f.field];
            let mut chars: Vec<char> = text.chars().collect();
            if pos < chars.len() {
                chars.remove(pos);
                *text = chars.into_iter().collect();
                if dir < 0 {
                    f.cursor -= 1;
                }
            }
        }
    }

    /// Confirm the add-provider form: validate, persist
    /// (append to `ai.toml` when provably safe, else
    /// state), activate the new provider, and reopen
    /// the dropdown on it.
    fn ai_form_confirm(&mut self) {
        let Some(form) = self.ai.form.take() else {
            return;
        };
        let name = form.fields[0].trim().to_string();
        let base_url = form.fields[1].trim().trim_end_matches('/').to_string();
        let api_key_env = form.fields[2].trim().to_string();
        let model = form.fields[3].trim().to_string();
        let fail = |form: ProviderForm, msg: String, m: &mut Model| {
            m.ai.form = Some(ProviderForm {
                error: Some(msg),
                ..form
            });
        };
        if name.is_empty() || base_url.is_empty() {
            fail(form, "a provider needs a name and a base URL".to_string(), self);
            return;
        }
        if self
            .ai
            .providers
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name))
        {
            fail(
                form,
                format!("a provider named {name} already exists"),
                self,
            );
            return;
        }
        let provider = ai::Provider {
            name: name.clone(),
            base_url,
            model,
            api_key_env,
        };
        match ai::append_provider(&provider) {
            ai::AppendOutcome::Appended => {
                self.ai_notice(format!("provider {name} added (saved to ai.toml)"));
            }
            ai::AppendOutcome::FellBack => {
                self.state_ai.providers.push(crate::state::AddedProvider {
                    name: provider.name.clone(),
                    base_url: provider.base_url.clone(),
                    model: provider.model.clone(),
                    api_key_env: provider.api_key_env.clone(),
                });
                self.ai_notice(format!(
                    "provider {name} added (stored in state.toml — ai.toml could not be appended to safely)"
                ));
            }
        }
        self.ai.providers.push(provider);
        self.ai.active_provider = self.ai.providers.len() - 1;
        self.state_ai.provider = Some(name);
        self.persist_state();
        self.ai_apply_provider();
        self.ai.dropdown = Some(AiDropdown {
            filter: String::new(),
            selected: self.ai.active_provider,
        });
        self.ai_fetch_models();
        if let Some(cfg) = self.ai.config.clone() {
            if cfg.wants_key() && ai::resolve_key(&cfg).is_none() {
                self.ai_notice(format!(
                    "{}: key not set — set {} in your shell",
                    cfg.provider_name, cfg.api_key_env
                ));
            }
        }
    }

    /// Drain the in-flight request's events (called on
    /// every event-loop iteration and poll timeout).
    pub fn poll_ai_events(&mut self) {
        self.poll_ai_models();
        let Some(rx) = self.ai.rx.take() else {
            return;
        };
        let mut flow = AiFlow::Streaming;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    let f = self.ai_on_event(ev);
                    if !matches!(f, AiFlow::Streaming) {
                        flow = f;
                        break;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // The worker vanished without a Done
                    // (a panic): surface it, never hang.
                    self.ai_collapse_thinking();
                    self.ai.entries.push(AiEntry::Notice(
                        "error — the request ended unexpectedly".to_string(),
                    ));
                    self.ai.log_turn_error = true;
                    flow = AiFlow::Finished;
                    break;
                }
            }
        }
        match flow {
            AiFlow::Streaming => self.ai.rx = Some(rx),
            AiFlow::Finished => {
                self.ai.cancel = None;
                self.ai_log_turn_finish();
            }
            AiFlow::Again => self.ai_dispatch(),
            AiFlow::Fetch(need, raw) => self.ai_do_fetch(need, raw),
        }
    }

    /// Apply one stream event to the transcript.
    fn ai_on_event(&mut self, ev: ai::AiEvent) -> AiFlow {
        match ev {
            ai::AiEvent::Reasoning(s) => {
                if self.ai.log_first_event.is_none() {
                    self.ai.log_first_event = Some(Instant::now());
                }
                let idx = match self.ai.thinking_entry {
                    Some(i) => i,
                    None => {
                        self.ai.entries.push(AiEntry::Thinking {
                            text: String::new(),
                            expanded: true,
                        });
                        let i = self.ai.entries.len() - 1;
                        self.ai.thinking_entry = Some(i);
                        i
                    }
                };
                if let Some(AiEntry::Thinking { text, .. }) = self.ai.entries.get_mut(idx) {
                    text.push_str(&s);
                }
                AiFlow::Streaming
            }
            ai::AiEvent::Token(s) => {
                if self.ai.log_first_event.is_none() {
                    self.ai.log_first_event = Some(Instant::now());
                }
                let idx = match self.ai.answer_entry {
                    Some(i) => i,
                    None => {
                        self.ai.entries.push(AiEntry::Answer {
                            text: String::new(),
                            usage: None,
                            cancelled: false,
                        });
                        let i = self.ai.entries.len() - 1;
                        self.ai.answer_entry = Some(i);
                        i
                    }
                };
                if let Some(AiEntry::Answer { text, .. }) = self.ai.entries.get_mut(idx) {
                    text.push_str(&s);
                }
                AiFlow::Streaming
            }
            ai::AiEvent::Error(msg) => {
                self.ai_collapse_thinking();
                self.ai.entries
                    .push(AiEntry::Notice(format!("error — {msg}")));
                self.ai.thinking_entry = None;
                self.ai.answer_entry = None;
                self.ai.log_turn_error = true;
                AiFlow::Finished
            }
            ai::AiEvent::Done { usage } => self.ai_finish_done(usage),
        }
    }

    /// A completed reply: attach usage, record it in
    /// history, and run the NEED check — a reply
    /// containing a NEED line is a fetch request, not a
    /// final answer (unless the model has been told to
    /// answer with what it has).
    fn ai_finish_done(&mut self, usage: Option<ai::Usage>) -> AiFlow {
        self.ai_collapse_thinking();
        self.ai.thinking_entry = None;
        let aidx = self.ai.answer_entry.take();
        let text = match aidx {
            Some(i) => {
                if let Some(AiEntry::Answer { usage: u, .. }) = self.ai.entries.get_mut(i) {
                    *u = usage;
                }
                match self.ai.entries.get(i) {
                    Some(AiEntry::Answer { text, .. }) => text.clone(),
                    _ => String::new(),
                }
            }
            None => String::new(),
        };
        if text.is_empty() {
            self.ai.entries.push(AiEntry::Notice(
                "the model returned an empty answer".to_string(),
            ));
            return AiFlow::Finished;
        }
        self.ai.history.push(ai::ChatMessage::assistant(text.clone()));
        if !self.ai.must_answer {
            if let Some(need) = ai::parse_need(&text) {
                if self.ai.fetch_rounds < ai::MAX_FETCH_ROUNDS {
                    // Drop the NEED reply's entry: it was
                    // a request, not an answer.
                    if let Some(i) = aidx {
                        self.ai.entries.remove(i);
                    }
                    let raw = text
                        .lines()
                        .find(|l| l.trim_start().starts_with("NEED:"))
                        .map(|l| l.trim().to_string());
                    return AiFlow::Fetch(need, raw);
                }
                self.ai.must_answer = true;
                self.ai.log_turn_cap = true;
                self.ai.history.push(ai::ChatMessage::user(
                    "You have used all your fetches for this question. \
                     Answer with what you have, and say what you could not verify."
                        .to_string(),
                ));
                return AiFlow::Again;
            }
        }
        self.ai.must_answer = false;
        AiFlow::Finished
    }

    /// Run one NEED fetch locally and dispatch the
    /// follow-up request with the chunk in history.
    fn ai_do_fetch(&mut self, need: ai::Need, raw_line: Option<String>) {
        self.ai.fetch_rounds += 1;
        let fetch_started = Instant::now();
        let fetched = self.ai_fetch(&need);
        // The retrieval is a research-log event: the
        // request that triggered it is the request
        // just finished (the current per-turn count).
        if let (Some(log), Some(tid)) = (self.ai.log.clone(), self.ai.log_turn) {
            self.ai.log_ret_seq += 1;
            let (kind, argument) = match &need {
                ai::Need::Lines(a, b) => ("lines", format!("{a}-{b}")),
                ai::Need::Section(p) => ("section", p.clone()),
                ai::Need::Find(t) => ("find", t.clone()),
            };
            log.retrieval(
                tid,
                self.ai.log_ret_seq,
                self.ai.log_req_seq,
                kind,
                &argument,
                raw_line.as_deref(),
                &fetched.content,
                fetched.line_count,
                fetch_started.elapsed().as_millis() as u64,
            );
        }
        let notice = if fetched.line_count > 0 {
            format!(
                "fetching {} · +{} lines",
                fetched.label, fetched.line_count
            )
        } else {
            format!("fetching {} · nothing found", fetched.label)
        };
        self.ai.entries.push(AiEntry::Notice(notice));
        self.ai.history.push(ai::ChatMessage::user(fetched.content));
        self.ai.follow = true;
        self.ai_dispatch();
    }

    /// Resolve a NEED request against the current file:
    /// exact local text, labeled for the conversation.
    fn ai_fetch(&self, need: &ai::Need) -> ai::Fetched {
        match need {
            ai::Need::Lines(a, b) => {
                let (lo, hi) = (*a.min(b), *a.max(b));
                let lo = lo.max(1);
                let hi = hi.min(self.lines.len());
                if lo > hi {
                    return ai::Fetched {
                        label: format!("lines {a}–{b}"),
                        line_count: 0,
                        content: format!(
                            "[gev fetched: lines {a}–{b}]\nThat range is outside the file ({} lines).",
                            self.lines.len()
                        ),
                    };
                }
                let chunk: Vec<String> = (lo..=hi)
                    .map(|n| format!("{n}: {}", self.lines[n - 1]))
                    .collect();
                ai::Fetched {
                    label: format!("lines {lo}–{hi}"),
                    line_count: hi - lo + 1,
                    content: format!("[gev fetched: lines {lo}–{hi}]\n{}", chunk.join("\n")),
                }
            }
            ai::Need::Section(path) => {
                // All sections, by their breadcrumb path
                // (without the file name — the protocol's
                // spelling).
                fn collect<'a>(
                    sections: &'a [Section],
                    trail: &mut Vec<String>,
                    out: &mut Vec<(String, &'a Section)>,
                ) {
                    for s in sections {
                        trail.push(ai::section_title(s));
                        out.push((trail.join(" > "), s));
                        collect(&s.children, trail, out);
                        trail.pop();
                    }
                }
                let mut all: Vec<(String, &Section)> = Vec::new();
                collect(self.active_sections(), &mut Vec::new(), &mut all);
                let found = all
                    .iter()
                    .find(|(p, _)| p == path)
                    .map(|(_, s)| *s)
                    .or_else(|| {
                        let named: Vec<&Section> = all
                            .iter()
                            .filter(|(p, _)| p.rsplit(" > ").next() == Some(path.as_str()))
                            .map(|(_, s)| *s)
                            .collect();
                        if named.len() == 1 {
                            Some(named[0])
                        } else {
                            None
                        }
                    });
                match found {
                    Some(s) => {
                        let (a, b) = (s.start_line, s.end_line.max(s.start_line));
                        let chunk: Vec<String> = (a..=b.min(self.lines.len()))
                            .map(|n| format!("{n}: {}", self.lines[n - 1]))
                            .collect();
                        ai::Fetched {
                            label: format!("section \"{path}\""),
                            line_count: chunk.len(),
                            content: format!(
                                "[gev fetched: section \"{path}\" (lines {a}–{b})]\n{}",
                                chunk.join("\n")
                            ),
                        }
                    }
                    None => {
                        let mut listing: Vec<&str> =
                            all.iter().map(|(p, _)| p.as_str()).collect();
                        listing.truncate(20);
                        ai::Fetched {
                            label: format!("section \"{path}\""),
                            line_count: 0,
                            content: format!(
                                "[gev fetched: section \"{path}\"]\nNo section matches that path. Sections include:\n{}",
                                listing.join("\n")
                            ),
                        }
                    }
                }
            }
            ai::Need::Find(term) => {
                let line_refs: Vec<&str> = self.lines.iter().map(String::as_str).collect();
                let matches = crate::find::find_all(&line_refs, term);
                let mut seen: Vec<usize> = Vec::new();
                for m in &matches {
                    if !seen.contains(&m.line) {
                        seen.push(m.line);
                    }
                }
                if seen.is_empty() {
                    return ai::Fetched {
                        label: format!("find \"{term}\""),
                        line_count: 0,
                        content: format!("[gev fetched: find \"{term}\"]\nNo matches in this file."),
                    };
                }
                let total = seen.len();
                let shown = &seen[..total.min(50)];
                let mut chunk: Vec<String> = shown
                    .iter()
                    .map(|&l| format!("{}: {}", l + 1, self.lines[l]))
                    .collect();
                if total > shown.len() {
                    chunk.push(format!("… and {} more matching lines", total - shown.len()));
                }
                ai::Fetched {
                    label: format!("find \"{term}\""),
                    line_count: shown.len(),
                    content: format!("[gev fetched: find \"{term}\"]\n{}", chunk.join("\n")),
                }
            }
        }
    }

    /// Cancel the in-flight request (Esc while
    /// streaming): the partial answer stays, marked
    /// cancelled, and enters history; with no answer
    /// text yet, the pending question leaves history
    /// instead, so the wire record stays well-formed.
    fn ai_cancel(&mut self) {
        // Research logging: the panel claims the
        // in-flight request's end with whatever partial
        // response has arrived (the worker, still
        // blocked on the stream, would otherwise claim
        // it later and less completely), and the turn
        // closes as cancelled.
        if let (Some(log), Some(tid)) = (self.ai.log.clone(), self.ai.log_turn.take()) {
            let content = self
                .ai
                .answer_entry
                .and_then(|i| match self.ai.entries.get(i) {
                    Some(AiEntry::Answer { text, .. }) => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let reasoning = self
                .ai
                .thinking_entry
                .and_then(|i| match self.ai.entries.get(i) {
                    Some(AiEntry::Thinking { text, .. }) => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let duration_ms = self
                .ai
                .log_req_started
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);
            let ttft_ms = self
                .ai
                .log_req_started
                .zip(self.ai.log_first_event)
                .map(|(a, b)| b.duration_since(a).as_millis() as u64);
            log.request_end(ailog::RequestEnd {
                turn_id: tid,
                request_id: self.ai.log_req_seq,
                outcome: "cancelled",
                status: None,
                duration_ms,
                time_to_first_token_ms: ttft_ms,
                usage: None,
                error: None,
                response: Some(ailog::ResponseData {
                    content,
                    reasoning,
                    need_line: None,
                    partial: true,
                }),
            });
            log.turn_end(tid, "cancelled");
        }
        if let Some(c) = &self.ai.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.ai.rx = None;
        self.ai.cancel = None;
        self.ai_collapse_thinking();
        self.ai.thinking_entry = None;
        match self.ai.answer_entry.take() {
            Some(i) => {
                let mut text = String::new();
                if let Some(AiEntry::Answer {
                    text: t, cancelled, ..
                }) = self.ai.entries.get_mut(i)
                {
                    *cancelled = true;
                    text = t.clone();
                }
                if !text.is_empty() {
                    self.ai.history.push(ai::ChatMessage::assistant(text));
                } else if matches!(self.ai.history.last(), Some(m) if m.role == "user") {
                    self.ai.history.pop();
                }
            }
            None => {
                if matches!(self.ai.history.last(), Some(m) if m.role == "user") {
                    self.ai.history.pop();
                }
                self.ai.entries
                    .push(AiEntry::Notice("cancelled".to_string()));
            }
        }
    }

    /// Collapse every thinking block (an answer
    /// completing — or a stream ending — folds the
    /// reasoning back to its header).
    fn ai_collapse_thinking(&mut self) {
        for e in self.ai.entries.iter_mut() {
            if let AiEntry::Thinking { expanded, .. } = e {
                *expanded = false;
            }
        }
    }

    /// Toggle one thinking block's expansion (Enter on
    /// an empty input, or a click on its header).
    fn ai_toggle_thinking(&mut self, entry: usize) {
        if let Some(AiEntry::Thinking { expanded, .. }) = self.ai.entries.get_mut(entry) {
            *expanded = !*expanded;
        }
    }

    /// Scroll the transcript by `delta` lines (keys and
    /// wheel share it): scrolling up sticks where it
    /// lands; reaching the bottom re-arms follow mode.
    fn ai_scroll(&mut self, delta: i32) {
        let max = self.ai.last_total.saturating_sub(self.ai.last_visible);
        if delta < 0 {
            if self.ai.follow {
                self.ai.scroll = max;
            }
            self.ai.follow = false;
            self.ai.scroll = self.ai.scroll.saturating_sub(delta.unsigned_abs() as usize);
        } else {
            self.ai.scroll = (self.ai.scroll + delta as usize).min(max);
            if self.ai.scroll >= max {
                self.ai.follow = true;
            }
        }
    }

    /// Insert a character at the input cursor.
    fn ai_insert(&mut self, c: char) {
        let mut chars: Vec<char> = self.ai.input.chars().collect();
        let at = self.ai.input_cursor.min(chars.len());
        chars.insert(at, c);
        self.ai.input = chars.into_iter().collect();
        self.ai.input_cursor = at + 1;
        self.ai.cap_warned = false;
    }

    /// Delete from the input: `dir < 0` erases before
    /// the cursor (Backspace), `dir > 0` at it (Delete).
    fn ai_delete(&mut self, dir: i32) -> bool {
        let chars: Vec<char> = self.ai.input.chars().collect();
        let cursor = self.ai.input_cursor.min(chars.len());
        let at = if dir < 0 {
            if cursor == 0 {
                return false;
            }
            cursor - 1
        } else {
            if cursor >= chars.len() {
                return false;
            }
            cursor
        };
        let mut next: Vec<char> = chars[..at].to_vec();
        next.extend_from_slice(&chars[at + 1..]);
        self.ai.input = next.into_iter().collect();
        self.ai.input_cursor = at;
        self.ai.cap_warned = false;
        true
    }

    /// The panel owns the keys while it is open: text
    /// edits the input, ↑/↓ and PgUp/PgDn scroll the
    /// transcript, Enter sends (or, on an empty input,
    /// toggles the last thinking block), Esc cancels a
    /// stream or closes the panel.
    fn handle_ai_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // The switcher dropdown and the add-provider
        // form own the keys while either is open.
        if self.ai.dropdown.is_some() {
            return self.handle_dropdown_key(key);
        }
        if self.ai.form.is_some() {
            return self.handle_form_key(key);
        }
        match key.code {
            KeyCode::Char('p' | 'P') if ctrl => self.ai_toggle_dropdown(),
            KeyCode::Esc => {
                if self.ai.streaming() {
                    self.ai_cancel();
                } else {
                    self.ai.open = false;
                }
            }
            KeyCode::Enter => {
                if self.ai.streaming() {
                    // Enter is inert mid-stream.
                } else if self.ai.input.trim().is_empty()
                    && self
                        .ai
                        .entries
                        .iter()
                        .any(|e| matches!(e, AiEntry::Thinking { .. }))
                {
                    if let Some(i) = self
                        .ai
                        .entries
                        .iter()
                        .rposition(|e| matches!(e, AiEntry::Thinking { .. }))
                    {
                        self.ai_toggle_thinking(i);
                    }
                } else {
                    self.ai_send();
                }
            }
            KeyCode::Up => self.ai_scroll(-1),
            KeyCode::Down => self.ai_scroll(1),
            KeyCode::PageUp => self.ai_scroll(-(self.panel_rows() as i32)),
            KeyCode::PageDown => self.ai_scroll(self.panel_rows() as i32),
            KeyCode::Backspace => {
                self.ai_delete(-1);
            }
            KeyCode::Delete => {
                self.ai_delete(1);
            }
            KeyCode::Left => {
                self.ai.input_cursor = self.ai.input_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let n = self.ai.input.chars().count();
                self.ai.input_cursor = (self.ai.input_cursor + 1).min(n);
            }
            KeyCode::Home => self.ai.input_cursor = 0,
            KeyCode::End => {
                self.ai.input_cursor = self.ai.input.chars().count();
            }
            KeyCode::Char(c) if !ctrl && !alt => self.ai_insert(c),
            _ => {}
        }
        false
    }

    /// The transcript as display lines at `width`: each
    /// line carries the thinking-entry index when it is
    /// a thinking header (the mouse hit test's input).
    fn ai_transcript_lines(&self, width: usize) -> Vec<(Option<usize>, Line<'static>)> {
        let ui = self.theme.ui();
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        // The thinking text takes the theme's [ui]
        // `thinking` style (its header one step bolder):
        // a readable mid gray by default — the original
        // dark-gray + DIM painting was too dark to read.
        let thinking_head = ui.thinking.add_modifier(Modifier::BOLD);
        let thinking_body = ui.thinking;
        let text_w = width.saturating_sub(2).max(1);
        let mut out: Vec<(Option<usize>, Line<'static>)> = Vec::new();
        for (idx, entry) in self.ai.entries.iter().enumerate() {
            if !out.is_empty() {
                out.push((None, Line::from("")));
            }
            match entry {
                AiEntry::Question(q) => {
                    for (i, seg) in wrap_text(q, text_w).into_iter().enumerate() {
                        let prefix = if i == 0 { "› " } else { "  " };
                        out.push((
                            None,
                            Line::from(vec![Span::styled(prefix, accent), Span::raw(seg)]),
                        ));
                    }
                }
                AiEntry::Thinking { text, expanded } => {
                    let header = if *expanded {
                        "▾ thinking"
                    } else {
                        "▸ thinking"
                    };
                    out.push((
                        Some(idx),
                        Line::from(Span::styled(header.to_string(), thinking_head)),
                    ));
                    if *expanded {
                        for seg in wrap_text(text, text_w) {
                            out.push((
                                None,
                                Line::from(Span::styled(format!("  {seg}"), thinking_body)),
                            ));
                        }
                    }
                }
                AiEntry::Answer {
                    text,
                    usage,
                    cancelled,
                } => {
                    for seg in wrap_text(text, width.max(1)) {
                        out.push((None, Line::from(Span::raw(seg))));
                    }
                    if *cancelled {
                        out.push((
                            None,
                            Line::from(Span::styled("(cancelled)".to_string(), muted)),
                        ));
                    }
                    let usage_line = match usage {
                        Some(u) => u.line(),
                        None => String::new(),
                    };
                    let usage_line = if !usage_line.is_empty() {
                        usage_line
                    } else if usage.is_none() && !text.is_empty() {
                        format!(
                            "· {} tokens out (estimate)",
                            ai::fmt_tokens(ai::est_tokens(text))
                        )
                    } else {
                        String::new()
                    };
                    if !usage_line.is_empty() {
                        out.push((
                            None,
                            Line::from(Span::styled(usage_line, muted)),
                        ));
                    }
                }
                AiEntry::Notice(s) => {
                    for seg in wrap_text(s, text_w) {
                        out.push((
                            None,
                            Line::from(Span::styled(format!("  {seg}"), muted)),
                        ));
                    }
                }
            }
        }
        out
    }

    /// The input's rendered lines (at most three) plus
    /// the cursor's (line, column) within them: the
    /// input is one logical line, wrapped; when it
    /// wraps past three lines the window follows the
    /// cursor.
    fn ai_input_render(&self, width: usize) -> (Vec<Line<'static>>, usize, usize) {
        let ui = self.theme.ui();
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let text_w = width.saturating_sub(2).max(1);
        // Wrap with char offsets, so the cursor maps to
        // a rendered cell.
        let chars: Vec<char> = self.ai.input.chars().collect();
        let mut segments: Vec<(usize, String)> = Vec::new();
        let mut start = 0usize;
        loop {
            let remaining: String = chars[start..].iter().collect();
            if remaining.is_empty() {
                if segments.is_empty() {
                    segments.push((0, String::new()));
                }
                break;
            }
            let wrapped = wrap_line(&remaining, text_w);
            let head = wrapped[0].clone();
            let head_chars = head.chars().count();
            // A space consumed by the wrap does not
            // render; account for it in the next offset.
            let consumed = if head_chars < remaining.chars().count()
                && remaining.chars().nth(head_chars) == Some(' ')
            {
                head_chars + 1
            } else {
                head_chars
            };
            segments.push((start, head));
            start += consumed;
            if start >= chars.len() {
                break;
            }
        }
        let cursor = self.ai.input_cursor.min(chars.len());
        let cur_seg = segments
            .iter()
            .rposition(|(s, _)| *s <= cursor)
            .unwrap_or(0);
        let (win_start, win) = if segments.len() <= 3 {
            (0, &segments[..])
        } else {
            let ws = cur_seg.saturating_sub(1).min(segments.len() - 3);
            (ws, &segments[ws..ws + 3])
        };
        let mut lines = Vec::new();
        for (i, (_, seg)) in win.iter().enumerate() {
            let prefix = if win_start + i == 0 { "› " } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(prefix, accent),
                Span::raw(seg.clone()),
            ]));
        }
        let (seg_start, seg_text) = &segments[cur_seg];
        let col = 2 + seg_text
            .chars()
            .take(cursor - seg_start)
            .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
            .sum::<usize>();
        (lines, cur_seg - win_start, col)
    }

    /// Render the AI panel into `rect` (a top-bordered
    /// block at the content area's bottom): transcript,
    /// preview line, input. Returns the input cursor's
    /// terminal position. Records the panel rect and
    /// the thinking-header rows for the mouse handler.
    /// The switcher dropdown's display lines, windowed
    /// so the selected row stays visible: a header, the
    /// provider rows, the add row, a models status line
    /// when the list is loading / failed / filtered
    /// empty, then the model rows.
    fn ai_dropdown_lines(&self, ui: &crate::theme::UiTheme) -> Vec<Line<'static>> {
        let muted = Style::default().fg(Color::DarkGray);
        let selected_style = Style::default().fg(Color::Black).bg(ui.accent);
        let dropdown = self.ai.dropdown.as_ref();
        let filter = dropdown.map(|d| d.filter.clone()).unwrap_or_default();
        let selected = dropdown.map(|d| d.selected).unwrap_or(0);
        let items = self.dropdown_items();
        let active_name = self
            .ai
            .providers
            .get(self.ai.active_provider)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let mut header = format!(" providers · models for {active_name}");
        if !filter.is_empty() {
            header.push_str(&format!(" · filter: {filter}"));
        }
        let mut rows: Vec<(Option<usize>, Line<'static>)> =
            vec![(None, Line::from(Span::styled(header, muted)))];
        let mut status_shown = false;
        for (item_idx, item) in items.iter().enumerate() {
            if matches!(item, DropItem::Model(_) | DropItem::CurrentModel) && !status_shown {
                status_shown = true;
                if let Some(err) = self.ai_models_err() {
                    rows.push((
                        None,
                        Line::from(Span::styled(format!(" models: {err}"), muted)),
                    ));
                }
            }
            let style = if item_idx == selected {
                selected_style
            } else {
                Style::default()
            };
            let text = match item {
                DropItem::Provider(i) => {
                    let p = &self.ai.providers[*i];
                    let mut t = format!(" provider: {}", p.name);
                    if *i == self.ai.active_provider {
                        t.push_str(" (active)");
                    }
                    if p.wants_key() && ai::resolve_provider_key(p).is_none() {
                        t.push_str(" · key not set");
                    }
                    t
                }
                DropItem::AddProvider => " + add provider…".to_string(),
                DropItem::Model(i) => {
                    let mut t = String::new();
                    if let Some(m) = self.ai_models_ok().and_then(|list| list.get(*i)) {
                        t = format!(" {}", m.id);
                        if let Some(ctx) = m.context_length {
                            t.push_str(&format!(" · {}", fmt_ctx(ctx)));
                        }
                        if m.free {
                            t.push_str(" · FREE");
                        }
                    }
                    t
                }
                DropItem::CurrentModel => {
                    let cur = self
                        .ai
                        .config
                        .as_ref()
                        .map(|c| c.model.clone())
                        .unwrap_or_default();
                    format!(" {cur} (current)")
                }
            };
            rows.push((Some(item_idx), Line::from(Span::styled(text, style))));
        }
        if !status_shown {
            if self.ai_models_err().is_none() && self.ai_models_ok().is_none() {
                rows.push((
                    None,
                    Line::from(Span::styled(" models: loading…".to_string(), muted)),
                ));
            } else if self.ai_models_ok().is_some()
                && !items.iter().any(|i| matches!(i, DropItem::Model(_)))
            {
                rows.push((
                    None,
                    Line::from(Span::styled(
                        format!(" models: no match for \"{filter}\""),
                        muted,
                    )),
                ));
            }
        }
        // Window around the selected row.
        let total = rows.len();
        let visible = self.ai.last_visible.max(1);
        if total <= visible {
            return rows.into_iter().map(|(_, line)| line).collect();
        }
        let sel_row = rows
            .iter()
            .position(|(idx, _)| *idx == Some(selected))
            .unwrap_or(0);
        let start = sel_row
            .saturating_sub(visible - 1)
            .min(total.saturating_sub(visible));
        rows.into_iter()
            .skip(start)
            .take(visible)
            .map(|(_, line)| line)
            .collect()
    }

    /// Render the add-provider form into the panel's
    /// inner rect; returns the text cursor position for
    /// the focused field.
    fn render_ai_form(
        &self,
        frame: &mut Frame,
        inner: Rect,
        ui: &crate::theme::UiTheme,
    ) -> (u16, u16) {
        use unicode_width::UnicodeWidthChar as _;
        let form = self.ai.form.as_ref().expect("the form is open");
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        const LABELS: [&str; 4] = ["Name", "Base URL", "API key env", "Model"];
        const HINTS: [&str; 4] = [
            "e.g. Ollama (local)",
            "e.g. http://localhost:11434/v1",
            "the env var NAME — never the key itself",
            "optional — or pick later with Ctrl+P",
        ];
        let mut lines: Vec<Line<'static>> =
            vec![Line::from(Span::styled(" add provider", accent))];
        let mut cursor = (inner.x, inner.y);
        for (i, label) in LABELS.iter().enumerate() {
            let value = &form.fields[i];
            let active = i == form.field;
            let label_style = if active { accent } else { muted };
            let mut spans = vec![Span::styled(format!(" {label:<12}: "), label_style)];
            if value.is_empty() {
                spans.push(Span::styled(HINTS[i].to_string(), muted));
            } else {
                spans.push(Span::raw(value.clone()));
            }
            if active {
                let before: usize = value
                    .chars()
                    .take(form.cursor)
                    .map(|c| c.width().unwrap_or(0))
                    .sum();
                cursor = (
                    inner.x + 15 + before as u16,
                    inner.y + 1 + i as u16,
                );
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " Tab next field · Enter confirm · Esc cancel — only the env var NAME is stored; the key stays in your shell",
            muted,
        )));
        if let Some(error) = &form.error {
            lines.push(Line::from(Span::styled(format!(" ! {error}"), accent)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        (
            cursor.0.min(inner.x + inner.width.saturating_sub(1)),
            cursor.1.min(inner.y + inner.height.saturating_sub(1)),
        )
    }

    fn render_ai_panel(&mut self, frame: &mut Frame, rect: Rect) -> Option<(u16, u16)> {
        let ui = self.theme.ui().clone();
        // The title is the provider/model chip: clicking
        // it (or Ctrl+P) opens the switcher.
        let (provider_name, model_name, key_missing) = match &self.ai.config {
            Some(c) => (
                c.provider_name.clone(),
                if c.model.trim().is_empty() {
                    "(no model)".to_string()
                } else {
                    c.model.clone()
                },
                c.wants_key() && ai::resolve_key(c).is_none(),
            ),
            None => (String::new(), String::new(), false),
        };
        let title = if self.ai.streaming() {
            format!(
                " ask · {provider_name} · {model_name} · streaming — Esc cancels "
            )
        } else if key_missing {
            format!(" ask · {provider_name} · {model_name} · key not set ")
        } else {
            format!(" ask · {provider_name} · {model_name} ")
        };
        let mut border_style = Style::default().fg(ui.accent);
        if let Some(bg) = ui.chrome_background {
            border_style = border_style.bg(bg);
        }
        let block = Block::default()
            .borders(Borders::TOP)
            .border_style(border_style)
            .title(title);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        self.ai.rect = Some(inner);
        self.ai.outer_rect = Some(rect);
        if inner.width == 0 || inner.height == 0 {
            self.ai.thinking_hits.clear();
            return None;
        }
        // The add-provider form takes the whole panel.
        if self.ai.form.is_some() {
            self.ai.thinking_hits.clear();
            return Some(self.render_ai_form(frame, inner, &ui));
        }
        let width = inner.width as usize;
        let (input_lines, cursor_line, cursor_col) = self.ai_input_render(width);
        let input_h = input_lines.len() as u16;
        let transcript_h = inner.height.saturating_sub(1 + input_h);
        let all = self.ai_transcript_lines(width);
        self.ai.last_total = all.len();
        self.ai.last_visible = transcript_h as usize;
        let max_scroll = all.len().saturating_sub(transcript_h as usize);
        if self.ai.follow {
            self.ai.scroll = max_scroll;
        }
        if self.ai.scroll > max_scroll {
            self.ai.scroll = max_scroll;
        }
        // The switcher dropdown replaces the transcript
        // area while open (the preview and input lines
        // below it stay live).
        if self.ai.dropdown.is_some() {
            self.ai.thinking_hits.clear();
            let lines = self.ai_dropdown_lines(&ui);
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            let preview = self.ai_preview();
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    preview,
                    Style::default().fg(Color::DarkGray),
                ))),
                Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
            );
            frame.render_widget(
                Paragraph::new(input_lines),
                Rect::new(inner.x, inner.y + transcript_h + 1, inner.width, input_h),
            );
            let cx = inner.x.saturating_add(cursor_col as u16);
            let cy = inner.y + transcript_h + 1 + cursor_line as u16;
            return if cx < inner.x + inner.width && cy < inner.y + inner.height {
                Some((cx, cy))
            } else {
                None
            };
        }
        let start = self.ai.scroll;
        let mut hits: Vec<(u16, usize)> = Vec::new();
        let mut rendered: Vec<Line> = Vec::new();
        for (i, (think, line)) in all
            .iter()
            .skip(start)
            .take(transcript_h as usize)
            .enumerate()
        {
            if let Some(entry) = think {
                hits.push((inner.y + i as u16, *entry));
            }
            rendered.push(line.clone());
        }
        self.ai.thinking_hits = hits;
        frame.render_widget(
            Paragraph::new(rendered),
            Rect::new(inner.x, inner.y, inner.width, transcript_h),
        );
        let preview = self.ai_preview();
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                preview,
                Style::default().fg(Color::DarkGray),
            ))),
            Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
        );
        frame.render_widget(
            Paragraph::new(input_lines),
            Rect::new(inner.x, inner.y + transcript_h + 1, inner.width, input_h),
        );
        let cx = inner.x.saturating_add(cursor_col as u16);
        let cy = inner.y + transcript_h + 1 + cursor_line as u16;
        if cx < inner.x + inner.width && cy < inner.y + inner.height {
            Some((cx, cy))
        } else {
            None
        }
    }
}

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
        // in the panel.
        model.poll_ai_events();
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
            continue;
        }
        match event::read()? {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if model.handle_key(key) {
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


#[cfg(test)]
mod tests;

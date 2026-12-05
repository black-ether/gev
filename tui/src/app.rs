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
mod tests {
    use super::*;
    use crate::model::RowKind;
    use crate::outline::{finish, outline_loaded};
    use rrg::model::{Section, Stats, Tier};

    fn loaded_for(display: &str, source: &str) -> outline::Loaded {
        let profiles = rrg::tier2::LazyProfiles::new(None);
        let (outline, lines) = outline_loaded(display, source.as_bytes(), source, &profiles);
        finish(outline, lines)
    }

    #[test]
    fn unknown_language_file_shows_badge() {
        let model = Model::new(loaded_for("probe.zzz", "hello\nworld\n"));
        assert_eq!(
            model.rows[0].text,
            "probe.zzz  [unknown language: generic outline]"
        );
    }

    #[test]
    fn invalid_theme_file_badges_header_and_keeps_defaults() {
        let loaded_theme = crate::theme::load_from_str(
            "not [valid toml",
            Some(std::path::PathBuf::from("/tmp/theme.toml")),
        );
        let model = Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme);
        assert!(model.theme_invalid);
        assert_eq!(model.theme, crate::theme::Theme::built_in());
        assert_eq!(
            model.rows[0].text,
            "sample.rs  [theme: invalid, using defaults]"
        );
    }

    #[test]
    fn t_key_cycles_presets_and_names_each_in_the_status() {
        use crate::theme::PresetId;
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert_eq!(m.theme, crate::theme::Theme::built_in());
        // No theme file: Custom is skipped, the cycle is
        // Default -> Midnight -> Contrast -> Bare -> Matrix
        // -> Default.
        for (name, preset) in [
            ("Midnight", PresetId::Midnight),
            ("Contrast", PresetId::Contrast),
            ("Bare", PresetId::Bare),
            ("Matrix", PresetId::Matrix),
            ("Default", PresetId::Default),
        ] {
            press(&mut m, KeyCode::Char('t'));
            assert_eq!(m.theme_set.active(), preset);
            assert_eq!(m.status.as_deref(), Some(format!("theme: {name}").as_str()));
            assert_eq!(m.theme, preset.builtin_theme().unwrap());
            assert!(!m.theme_invalid);
        }
        // Bare is the pre-chrome look: no frame.
        press(&mut m, KeyCode::Char('t'));
        press(&mut m, KeyCode::Char('t'));
        press(&mut m, KeyCode::Char('t'));
        assert_eq!(m.theme_set.active(), PresetId::Bare);
        assert!(!m.framed());
    }

    #[test]
    fn t_key_from_a_file_backed_custom_wraps_to_default() {
        use crate::theme::PresetId;
        let loaded_theme = crate::theme::load_from_str(
            "[highlight]\nkeyword = \"green\"\n",
            Some(std::path::PathBuf::from("/tmp/theme.toml")),
        );
        let file_theme = loaded_theme.theme.clone();
        let mut m = Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme);
        // Startup: the file makes Custom the active preset.
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        assert_eq!(m.theme, file_theme);
        // Custom is last in the order, so `t` wraps to
        // Default — and the file's green keyword goes away.
        press(&mut m, KeyCode::Char('t'));
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert_eq!(m.theme, crate::theme::Theme::built_in());
        assert_eq!(m.status.as_deref(), Some("theme: Default"));
        // All the way around, Custom lands on the file again.
        for _ in 0..5 {
            press(&mut m, KeyCode::Char('t'));
        }
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        assert_eq!(m.theme, file_theme);
    }

    #[test]
    fn t_in_edit_mode_types_the_letter_instead_of_switching() {
        use crate::theme::PresetId;
        let (mut m, _target, dir) = create_model("theme-t", "draft.rs");
        assert!(m.edit.is_some(), "a create session opens in edit mode");
        press(&mut m, KeyCode::Char('t'));
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "t");
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert_ne!(m.status.as_deref(), Some("theme: Midnight"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A temp dir holding (once written) a theme file for
    /// the live-reload tests; returns (dir, theme path).
    fn theme_watch_home(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "gev-theme-watch-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("theme.toml");
        (dir, path)
    }

    fn model_on_theme_file(path: &std::path::Path) -> Model {
        let loaded_theme = crate::theme::load_from_path(path);
        Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme)
    }

    #[test]
    fn poll_wait_is_the_theme_tick_when_idle() {
        let m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        assert_eq!(m.poll_wait(), std::time::Duration::from_millis(500));
    }

    #[test]
    fn live_reload_applies_a_valid_edit_while_on_custom() {
        use crate::theme::PresetId;
        let (dir, path) = theme_watch_home("valid-edit");
        std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
        let mut m = model_on_theme_file(&path);
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        // A no-change poll is a no-op.
        m.poll_theme_file();
        assert_eq!(m.status, None);
        // Rewrite with different content (and length, so
        // the signature moves even on a coarse-mtime fs).
        std::fs::write(
            &path,
            "[highlight]\nkeyword = \"light-magenta\"\nstring = \"gray\"\n",
        )
        .unwrap();
        m.poll_theme_file();
        assert!(!m.theme_invalid);
        assert_eq!(
            m.theme.style(crate::highlight::Group::Keyword),
            ratatui::style::Style::default().fg(ratatui::style::Color::LightMagenta)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn live_reload_invalid_edit_keeps_last_good_then_recovers() {
        let (dir, path) = theme_watch_home("invalid-edit");
        std::fs::write(&path, "[ui]\naccent = \"red\"\n").unwrap();
        let mut m = model_on_theme_file(&path);
        let good_theme = m.theme.clone();
        assert!(!m.theme_invalid);
        // Break the file: the last good look stays, the
        // badge appears.
        std::fs::write(&path, "not [valid toml at all, nope").unwrap();
        m.poll_theme_file();
        assert!(m.theme_invalid);
        assert_eq!(m.theme, good_theme);
        assert!(m.header.contains("[theme: invalid, using defaults]"));
        // Fix it with a different look: the badge clears
        // and the new look applies.
        std::fs::write(&path, "[ui]\naccent = \"green\"\nborder = \"plain\"\n").unwrap();
        m.poll_theme_file();
        assert!(!m.theme_invalid);
        assert!(!m.header.contains("[theme: invalid"));
        assert_eq!(m.theme.ui().accent, ratatui::style::Color::Green);
        assert_eq!(m.theme.ui().border, crate::theme::BorderStyle::Plain);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn live_reload_deletion_keeps_the_look() {
        use crate::theme::PresetId;
        let (dir, path) = theme_watch_home("deletion");
        std::fs::write(&path, "[ui]\naccent = \"red\"\n").unwrap();
        let mut m = model_on_theme_file(&path);
        let good_theme = m.theme.clone();
        std::fs::remove_file(&path).unwrap();
        m.poll_theme_file();
        assert_eq!(m.theme, good_theme);
        assert!(!m.theme_invalid);
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        assert!(m.theme_set.custom_available());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn live_reload_is_silent_on_a_builtin_preset() {
        use crate::theme::PresetId;
        let (dir, path) = theme_watch_home("silent");
        std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
        let mut m = model_on_theme_file(&path);
        press(&mut m, KeyCode::Char('t')); // Custom -> Default
        assert_eq!(m.theme_set.active(), PresetId::Default);
        std::fs::write(&path, "[highlight]\nkeyword = \"red\"\nstring = \"gray\"\n").unwrap();
        m.poll_theme_file();
        // Nothing visible moved…
        assert_eq!(m.theme, crate::theme::Theme::built_in());
        // …but cycling around to Custom lands on the
        // fresh file.
        for _ in 0..5 {
            press(&mut m, KeyCode::Char('t'));
        }
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        assert_eq!(
            m.theme.style(crate::highlight::Group::Keyword),
            ratatui::style::Style::default().fg(ratatui::style::Color::Red)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn live_reload_file_appearing_joins_the_cycle() {
        use crate::theme::PresetId;
        let (dir, path) = theme_watch_home("appearing");
        // No file at startup: Default, Custom unavailable.
        let mut m = model_on_theme_file(&path);
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert!(!m.theme_set.custom_available());
        std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
        m.poll_theme_file();
        assert!(m.theme_set.custom_available());
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert_eq!(m.theme, crate::theme::Theme::built_in());
        for _ in 0..5 {
            press(&mut m, KeyCode::Char('t'));
        }
        assert_eq!(m.theme_set.active(), PresetId::Custom);
        assert_eq!(
            m.theme.style(crate::highlight::Group::Keyword),
            ratatui::style::Style::default().fg(ratatui::style::Color::Green)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A temp dir holding (once written) a state file
    /// for the persistence tests; returns (dir, state
    /// path).
    fn state_home(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "gev-state-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.toml");
        (dir, path)
    }

    #[test]
    fn attach_with_no_stored_state_changes_and_writes_nothing() {
        let (dir, path) = state_home("fresh");
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m.attach_state(Some(path.clone()), PersistedState::default(), false);
        // The startup rules stand, and a no-change run
        // leaves no state file behind.
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert!(!m.compact);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn compact_toggle_persists_and_the_next_run_restores_it() {
        let (dir, path) = state_home("compact");
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m.attach_state(Some(path.clone()), PersistedState::default(), false);
        assert!(!path.exists(), "attaching alone writes nothing");
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        // Write-through: the file already holds the new
        // pair, before any exit.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Default\"\ncompact = true\ncomments = false\n"
        );
        // The next startup restores the stored choice.
        let stored = crate::state::load_from_path(&path);
        let mut m2 = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m2.attach_state(Some(path.clone()), stored, false);
        assert!(m2.compact);
        assert_eq!(m2.theme_set.active(), PresetId::Default);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cycling_to_a_preset_persists_and_the_next_run_restores_it() {
        use crate::theme::PresetId;
        let (dir, path) = state_home("preset");
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m.attach_state(Some(path.clone()), PersistedState::default(), false);
        // Default -> Midnight -> Contrast -> Bare -> Matrix.
        for _ in 0..4 {
            press(&mut m, KeyCode::Char('t'));
        }
        assert_eq!(m.theme_set.active(), PresetId::Matrix);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Matrix\"\ncompact = false\ncomments = false\n"
        );
        let stored = crate::state::load_from_path(&path);
        let mut m2 = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m2.attach_state(Some(path.clone()), stored, false);
        assert_eq!(m2.theme_set.active(), PresetId::Matrix);
        assert_eq!(m2.theme, PresetId::Matrix.builtin_theme().unwrap());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stored_custom_without_a_theme_file_falls_back_to_default() {
        let (dir, path) = state_home("custom-gone");
        // Model::new has no theme file, so Custom is not
        // available this run: the stored Custom cannot
        // apply and the startup selection stands. The
        // stored compact still applies — the fields are
        // independent.
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        m.attach_state(
            Some(path.clone()),
            PersistedState {
                preset: Some(PresetId::Custom),
                compact: Some(true),
                comments: None,
                ai: crate::state::AiSlice::default(),
            },
            false,
        );
        assert_eq!(m.theme_set.active(), PresetId::Default);
        assert!(m.compact);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn compact_flag_overrides_a_stored_false_and_persists_the_true() {
        let (dir, path) = state_home("flag");
        std::fs::write(&path, "preset = \"Bare\"\ncompact = false\n").unwrap();
        // Startup as main builds it for `--compact`: the
        // flag value is the model's initial compact.
        let mut m = Model::with_options(
            loaded_for("sample.rs", "fn main() {\n}\n"),
            LoadedTheme::built_in(),
            true,
        );
        let stored = crate::state::load_from_path(&path);
        m.attach_state(Some(path.clone()), stored, true);
        assert!(m.compact, "the flag wins over the stored false");
        assert_eq!(m.theme_set.active(), PresetId::Bare);
        // The effective pair was persisted at once.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Bare\"\ncompact = true\ncomments = false\n"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A Python file whose comments form three sections,
    /// with one code line before the first of them (a root
    /// gap line in either view).
    const COMMENT_RICH_PY: &str =
        "import os\n# Alpha section\nx = 1\n# Beta section\ny = 2\n# Gamma section\nz = 3\n";

    #[test]
    fn m_switches_to_comments_view_and_reports_the_counts() {
        let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Comments);
        assert_eq!(
            m.status.as_deref(),
            Some("comments: 3 sections · 43% of lines")
        );
        // The persistent cue: the header carries the badge.
        assert!(m.header.contains("[comments]"), "{}", m.header);
        // The rows are the comment sections; the leading
        // code line is a root gap row, and compact hides
        // it here exactly as in structure view.
        let titles: Vec<&str> = m
            .rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::Section { .. }))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(titles.len(), 3);
        assert!(titles[0].contains("Alpha section"));
        assert!(m.rows.iter().any(|r| matches!(r.kind, RowKind::RootLine { line_no: 1 })));
        press(&mut m, KeyCode::Char('c'));
        assert!(!m.rows.iter().any(|r| matches!(r.kind, RowKind::RootLine { .. })));
        press(&mut m, KeyCode::Char('c'));
        // And back out: structure view, badge gone.
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Structure);
        assert_eq!(m.status.as_deref(), Some("comments: off"));
        assert!(!m.header.contains("[comments]"));
    }

    #[test]
    fn m_on_an_unsupported_language_refuses_with_a_notice() {
        let mut m = Model::new(loaded_for("data.json", "{\"a\": 1}\n"));
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Structure);
        assert_eq!(
            m.status.as_deref(),
            Some("comments: no comment profile for json")
        );
    }

    #[test]
    fn m_with_too_few_sections_refuses_until_pressed_twice() {
        let mut m = Model::new(loaded_for("sample.py", "# Only section\nx = 1\n"));
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Structure);
        assert_eq!(
            m.status.as_deref(),
            Some(
                "comments: only 1 section (50% of lines) — not much to show · press m again to show anyway"
            )
        );
        // Another key in between disarms the force press:
        // the next `m` refuses again instead of switching.
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Structure);
        // Two in a row: the second press outranks the gate.
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Comments);
        assert_eq!(
            m.status.as_deref(),
            Some("comments: 1 section · 50% of lines")
        );
    }

    #[test]
    fn enter_in_comments_view_refuses_to_edit() {
        let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Comments);
        // Select a comment section row, then Enter.
        m.selected = m
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::Section { .. }))
            .unwrap();
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_none());
        assert_eq!(
            m.status.as_deref(),
            Some("editing isn't available in comments view yet")
        );
    }

    #[test]
    fn comments_choice_persists_and_restores_only_where_it_applies() {
        let (dir, path) = state_home("comments");
        let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
        m.attach_state(Some(path.clone()), PersistedState::default(), false);
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Comments);
        // Write-through: the file already holds the choice.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("comments = true"), "{text}");
        // The next run over the same file restores the view.
        let stored = crate::state::load_from_path(&path);
        let mut m2 = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
        m2.attach_state(Some(path.clone()), stored.clone(), false);
        assert_eq!(m2.view, ViewKind::Comments);
        // Over a file where the gate cannot pass, the same
        // stored choice starts in structure view and the
        // attach rewrites nothing.
        let before = std::fs::read_to_string(&path).unwrap();
        let mut m3 = Model::new(loaded_for("sample.py", "x = 1\n"));
        m3.attach_state(Some(path.clone()), stored, false);
        assert_eq!(m3.view, ViewKind::Structure);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_run_without_attach_never_writes_state() {
        // Models main never attaches (dumps, tests) hold
        // no state path: the same key presses write
        // nothing anywhere.
        let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        press(&mut m, KeyCode::Char('c'));
        press(&mut m, KeyCode::Char('t'));
        assert!(m.compact);
        assert_eq!(m.theme_set.active(), PresetId::Midnight);
        assert!(m.state_path.is_none());
    }

    #[test]
    fn known_language_file_has_no_badge() {
        let model = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        // The header is exactly the path, as the CLI prints it.
        assert_eq!(model.rows[0].text, "sample.rs");
    }

    #[test]
    fn invalid_outline_renders_tree_with_badge() {
        // Two overlapping sibling sections violate the partition
        // guarantee; no producer emits this exact shape, so build
        // it by hand. (Real producers do emit milder violations —
        // pp.ps1's overlapping chain-merge siblings — which is
        // why the policy is advisory.) Verification must still
        // run and surface the violation in the header, but the
        // tree renders: both sections appear as section rows,
        // not as a flat line list.
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "hand.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections: vec![
                Section::new("fn", "fn a() {", 1, 2),
                Section::new("fn", "fn a() {", 1, 2),
            ],
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        let model = Model::new(finish(outline, lines));
        assert_eq!(model.nodes.len(), 2);
        // Header + one section row per sibling — a tree, not the
        // old flat fallback (which showed one body row per line).
        assert_eq!(model.rows.len(), 3);
        assert_eq!(
            model.rows[0].text,
            "hand.rs  [outline: sibling sections overlap near L1]"
        );
        assert!(model.rows[1..]
            .iter()
            .all(|r| matches!(r.kind, RowKind::Section { .. })));
        assert_eq!(model.rows[1].text, "1 ▶ | fn a() {");
        assert_eq!(model.rows[2].text, "1 ▶ | fn a() {");
    }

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

    fn expanded_set(m: &Model) -> Vec<Path> {
        let mut v: Vec<Path> = m.expanded.iter().cloned().collect();
        v.sort();
        v
    }

    #[test]
    fn left_on_deep_body_line_collapses_innermost_section() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        expand(&mut m, &[0, 0, 0]);
        select_body(&mut m, 6); // stmt_c; — owned by c, two levels down
        press(&mut m, KeyCode::Left);
        // Only c collapsed, and the selection lands on its title.
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0, 0]));
    }

    #[test]
    fn left_on_expanded_title_collapses_that_section() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        select_section(&mut m, &[0, 0]);
        press(&mut m, KeyCode::Left);
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
    }

    #[test]
    fn left_on_collapsed_title_collapses_its_parent() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0, 0]); // b, collapsed
        press(&mut m, KeyCode::Left);
        assert_eq!(expanded_set(&m), Vec::<Path>::new());
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn left_at_top_level_with_nothing_expanded_is_noop() {
        let mut m = nested_model();
        select_section(&mut m, &[0]);
        let rows_before = m.rows.len();
        press(&mut m, KeyCode::Left);
        assert!(m.expanded.is_empty());
        assert_eq!(m.rows.len(), rows_before);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn right_on_collapsed_title_expands_it() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0, 0]);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
    }

    #[test]
    fn right_on_body_line_expands_owning_sections_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        // Line 9 is a's own body line *below* b's whole range:
        // expanding b inserts rows above it, so this also pins
        // that the selection stays on the same row, not the
        // same index.
        select_body(&mut m, 9);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, owner } => {
                assert_eq!(*line_no, 9);
                assert_eq!(owner, &vec![0]);
            }
            other => panic!("selection must stay on the line-9 body row, got {other:?}"),
        }
    }

    #[test]
    fn right_on_nested_body_line_expands_that_sections_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        select_body(&mut m, 4); // stmt_b; — owned by b, not by a
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, owner } => {
                assert_eq!(*line_no, 4);
                assert_eq!(owner, &vec![0, 0]);
            }
            other => panic!("selection must stay on the line-4 body row, got {other:?}"),
        }
    }

    #[test]
    fn right_pressed_twice_reveals_the_second_level() {
        let mut m = nested_model();
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Right); // a itself expands
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        press(&mut m, KeyCode::Right); // a's children expand: b
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        // The second level (c's title) is now visible, and the
        // selection never moved off a's title.
        assert!(m
            .rows
            .iter()
            .any(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![0, 0, 0])));
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        // A third press is a no-op: a's *direct* children are
        // all expanded (c is b's child, not a's).
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    }

    #[test]
    fn right_on_expanded_title_expands_its_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn right_on_leaf_body_line_is_noop() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        expand(&mut m, &[0, 0, 0]);
        select_body(&mut m, 6); // owned by the leaf c
        let rows_before = m.rows.len();
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
        assert_eq!(m.rows.len(), rows_before);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, .. } => assert_eq!(*line_no, 6),
            other => panic!("selection must stay on the line-6 body row, got {other:?}"),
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
    /// Returns the model and the file's path (the caller
    /// cleans it up).
    fn temp_model(name: &str, source: &str) -> (Model, std::path::PathBuf) {
        temp_model_ext(name, "rs", source)
    }

    fn temp_model_ext(name: &str, ext: &str, source: &str) -> (Model, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "gev-step1-{name}-{}.{ext}",
            std::process::id()
        ));
        std::fs::write(&path, source).expect("temp file writes");
        let display = path.to_string_lossy().into_owned();
        let profiles = rrg::tier2::LazyProfiles::new(None);
        let loaded = match outline::process_file(&display, &profiles) {
            Ok(loaded) => loaded,
            Err(_) => panic!("temp file must outline"),
        };
        (Model::new(loaded), path)
    }

    const TWO_ROOT_SRC: &str = "fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n";

    #[test]
    fn root_line_row_is_navigable_and_fold_keys_are_noops_on_it() {
        let (mut m, path) = temp_model("rootgap", TWO_ROOT_SRC);
        let gap = m
            .rows
            .iter()
            .position(|r| r.kind == (RowKind::RootLine { line_no: 4 }))
            .expect("root gap renders a numbered root line row");
        assert_eq!(m.rows[gap].text, "4   | ");
        // ↑/↓ land on it like any other row.
        m.selected = gap - 1;
        press(&mut m, KeyCode::Down);
        assert_eq!(m.selected, gap);
        press(&mut m, KeyCode::Down);
        assert_eq!(m.selected, gap + 1);
        press(&mut m, KeyCode::Up);
        assert_eq!(m.selected, gap);
        // → / ← on the owner-less row: no panic, no fold
        // change, selection stays put.
        let rows_before = m.rows.len();
        for code in [KeyCode::Right, KeyCode::Left] {
            press(&mut m, code);
            assert!(m.expanded.is_empty(), "{code:?} must not fold anything");
            assert_eq!(m.rows.len(), rows_before);
            assert_eq!(m.selected, gap);
            assert_eq!(m.rows[m.selected].kind, RowKind::RootLine { line_no: 4 });
        }
        // Enter on the gap row (Step 1): enters edit mode
        // on the section above the gap (a), with the buffer
        // covering a's range plus the trailing blank line
        // (lines 1..=4) and the cursor on the gap line.
        press(&mut m, KeyCode::Enter);
        let edit = m.edit.as_ref().expect("Enter on the gap enters edit mode");
        assert_eq!(edit.path, vec![0]);
        assert_eq!(edit.orig_range, (1, 4));
        assert_eq!(edit.lines.len(), 4);
        assert_eq!(edit.cursor_line, 3);
        assert!(!edit.dirty);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn edit_typing_stales_live_provider_and_refresh_recolours() {
        use crate::highlight::Group;
        let (mut m, path) = temp_model("livehl", TWO_ROOT_SRC);
        // Selection starts on a's title: Enter opens the
        // buffer, with a live provider attached and nothing
        // pending.
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some());
        assert!(m.live.as_ref().is_some_and(|l| !l.is_stale()));
        assert_eq!(m.rehighlight_wait(), None);
        let edit_row = |m: &Model, index: usize| {
            m.rows
                .iter()
                .find(|r| r.kind == (RowKind::Edit { index }))
                .expect("edit row exists")
                .clone()
        };
        // At open, `fn` on buffer line 0 is a keyword.
        assert!(edit_row(&m, 0)
            .spans
            .iter()
            .any(|&(_, _, g)| g == Group::Keyword));
        // Typing `x` (making `xfn`) marks the provider
        // stale and starts the debounce — but the rendered
        // spans are still the at-open ones: keystrokes
        // never block on a highlight pass.
        press(&mut m, KeyCode::Char('x'));
        assert!(m.live.as_ref().is_some_and(|l| l.is_stale()));
        assert!(m.rehighlight_wait().is_some());
        assert!(edit_row(&m, 0)
            .spans
            .iter()
            .any(|&(_, _, g)| g == Group::Keyword));
        // After the debounce interval, the refresh runs the
        // whole-file engine: `xfn` is no longer a keyword,
        // and the pending wait clears.
        std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
        m.refresh_rehighlight_if_due();
        assert_eq!(m.rehighlight_wait(), None);
        assert!(!edit_row(&m, 0)
            .spans
            .iter()
            .any(|&(_, _, g)| g == Group::Keyword));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn powershell_edit_uses_static_spans_and_no_live_provider() {
        use crate::highlight::Group;
        let src = "function Get-Thing {\n    # a comment\n    Write-Output \"hello\"\n}\n";
        let (mut m, path) = temp_model_ext("psstatic", "ps1", src);
        assert_eq!(m.outline.lang, "powershell");
        // The syntect fallback coloured the file at open:
        // the comment line carries a Comment span.
        let open = m.highlights.clone().expect("fallback highlights at open");
        assert!(
            open.line(2).iter().any(|&(_, _, g)| g == Group::Comment),
            "comment line coloured at open: {:?}",
            open.line(2)
        );
        // Enter opens the buffer with NO live provider —
        // fallback languages stay on the Static provider, so
        // no re-highlight is ever pending.
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some());
        assert!(m.live.is_none());
        assert_eq!(m.rehighlight_wait(), None);
        let edit_row = |m: &Model, index: usize| {
            m.rows
                .iter()
                .find(|r| r.kind == (RowKind::Edit { index }))
                .expect("edit row exists")
                .clone()
        };
        let before = edit_row(&m, 0).spans.clone();
        assert!(!before.is_empty(), "buffer line 0 carries the at-open spans");
        // Type a character and run out the debounce: the
        // rendered spans are still exactly the at-open ones
        // (with the live engine, `xfunction` would have lost
        // its styling on refresh).
        press(&mut m, KeyCode::Char('x'));
        std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
        m.refresh_rehighlight_if_due();
        assert!(m.live.is_none());
        assert_eq!(edit_row(&m, 0).spans, before);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn c_toggles_compact_mode_and_keeps_selection_on_its_row() {
        let mut m = two_root_model();
        assert!(!m.compact);
        // Rows: header, a, root line 4, b.
        assert_eq!(m.rows.len(), 4);
        // Select b's title, then toggle: the root line row
        // vanishes and the selection follows b's row.
        select_section(&mut m, &[1]);
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        assert_eq!(m.status.as_deref(), Some("compact: on"));
        assert_eq!(m.rows.len(), 3);
        assert!(
            m.rows
                .iter()
                .all(|r| !matches!(r.kind, RowKind::RootLine { .. }))
        );
        assert_eq!(selected_section_head(&m), Some(vec![1]));
        // Toggling back restores the truthful root, selection
        // still on b.
        press(&mut m, KeyCode::Char('c'));
        assert!(!m.compact);
        assert_eq!(m.status.as_deref(), Some("compact: off"));
        assert_eq!(m.rows.len(), 4);
        assert_eq!(selected_section_head(&m), Some(vec![1]));
    }

    #[test]
    fn c_on_a_root_line_row_that_compact_removes_does_not_panic() {
        let mut m = two_root_model();
        m.selected = m
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::RootLine { .. }))
            .expect("root line row exists");
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        // The anchored row is gone; the selection stays in
        // bounds on some other row.
        assert!(m.selected < m.rows.len());
        assert!(!matches!(m.rows[m.selected].kind, RowKind::RootLine { .. }));
    }

    #[test]
    fn c_on_a_file_with_no_root_lines_still_reports_the_toggle() {
        // Two adjacent sections with no gap lines between
        // or around them: compact mode removes nothing, so
        // the toggle's only visible effect is its status
        // line — the case that read as a dead key.
        let src = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let sections = vec![
            Section::new("fn", "fn a() {", 1, 3),
            Section::new("fn", "fn b() {", 4, 6),
        ];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "nogap.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        let mut m = Model::new(finish(outline, lines));
        let rows_before = m.rows.len();
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        assert_eq!(m.rows.len(), rows_before);
        assert_eq!(m.status.as_deref(), Some("compact: on"));
    }

    // ----- Step 1: Enter entry, edit mode, Esc flows -----

    const NESTED_SRC: &str = "fn a() {\n    stmt_a;\n    fn b() {\n        stmt_b;\n        fn c() {\n            stmt_c;\n        }\n    }\n}\n";

    #[test]
    fn enter_on_title_enters_edit_and_auto_expands() {
        let (mut m, path) = temp_model("title", NESTED_SRC);
        expand(&mut m, &[0]);
        select_section(&mut m, &[0, 0]); // b, collapsed
        press(&mut m, KeyCode::Enter);
        let edit = m.edit.as_ref().expect("Enter on a title enters edit mode");
        assert_eq!(edit.path, vec![0, 0]);
        assert_eq!(edit.orig_range, (3, 8));
        assert_eq!((edit.cursor_line, edit.cursor_col), (0, 0));
        assert!(!edit.dirty);
        // Entry auto-expands the edited section.
        assert!(m.expanded.contains(&vec![0, 0]));
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn enter_on_body_line_enters_on_owner_with_cursor_on_that_line() {
        let (mut m, path) = temp_model("body", NESTED_SRC);
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        select_body(&mut m, 4); // stmt_b; — owned by b (3..=8)
        press(&mut m, KeyCode::Enter);
        let edit = m.edit.as_ref().expect("Enter on a body line enters edit mode");
        assert_eq!(edit.path, vec![0, 0]);
        assert_eq!(edit.cursor_line, 4 - 3);
        assert_eq!(edit.cursor_col, 0);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn enter_on_file_start_gap_is_noop() {
        let (mut m, path) = temp_model("startgap", "\n\nfn a() {\n    x();\n}\n");
        m.selected = m
            .rows
            .iter()
            .position(|r| r.kind == (RowKind::RootLine { line_no: 1 }))
            .expect("the file-start gap renders root line rows");
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_none());
        assert!(m.status.is_none());
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn enter_without_file_backing_refuses_with_status() {
        // Hand-built models have `raw: None`.
        let mut m = nested_model();
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_none());
        assert_eq!(
            m.status.as_deref(),
            Some("editing unavailable: this view has no file backing")
        );
    }

    #[test]
    fn enter_on_read_only_file_is_refused_and_badges_header() {
        let (mut m, path) = temp_model("readonly", TWO_ROOT_SRC);
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).expect("make the temp file read-only");
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_none());
        assert!(m.read_only);
        assert!(
            m.rows[0].text.ends_with("  [read-only]"),
            "header gains the badge: {:?}",
            m.rows[0].text
        );
        assert!(m.status.is_some());
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&path, perms);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn editing_replaces_section_rows_and_suppresses_gap_root_lines() {
        let (mut m, path) = temp_model("render", TWO_ROOT_SRC);
        let (fresh, fresh_path) = temp_model("render-fresh", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some());
        // The buffer's four rows (a's range + trailing gap)
        // replace a's own rows, in place, right under the
        // header; no RootLine for line 4 remains.
        let edit_rows: Vec<usize> = m
            .rows
            .iter()
            .filter_map(|r| match r.kind {
                RowKind::Edit { index } => Some(index),
                _ => None,
            })
            .collect();
        assert_eq!(edit_rows, vec![0, 1, 2, 3]);
        assert_eq!(m.rows[1].kind, RowKind::Edit { index: 0 });
        assert!(
            m.rows
                .iter()
                .all(|r| !matches!(r.kind, RowKind::RootLine { .. })),
            "root lines inside the buffer range are suppressed"
        );
        // Rows outside the section are unchanged: b's header
        // row reads exactly as in the fresh view model.
        let b_text = |rows: &[Row]| {
            rows.iter()
                .find(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
                .expect("b's header row exists")
                .text
                .clone()
        };
        assert_eq!(b_text(&m.rows), b_text(&fresh.rows));
        // The selection sits on the cursor's buffer line.
        assert_eq!(m.rows[m.selected].kind, RowKind::Edit { index: 0 });
        assert_eq!(m.cursor_pos.map(|(_, c)| c), Some(6));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
        std::fs::remove_file(&fresh_path).expect("temp file is cleaned up");
    }

    #[test]
    fn live_renumbering_shifts_section_below_buffer_and_discard_snaps_back() {
        // Step 1.5 Feature 2: TWO_ROOT_SRC — a's buffer is
        // lines 1-4 (range + trailing gap), b starts at 5.
        let (mut m, path) = temp_model("renumber", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        let b_text = |m: &Model| {
            m.rows
                .iter()
                .find(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
                .expect("b's header row exists")
                .text
                .clone()
        };
        assert_eq!(b_text(&m), "5 ▶ | fn b() {");
        // Split a buffer line: delta +1, b displays 6 —
        // while its stored start stays 5 pre-save.
        press(&mut m, KeyCode::Enter);
        assert_eq!(m.edit.as_ref().unwrap().delta(), 1);
        assert_eq!(b_text(&m), "6 ▶ | fn b() {");
        assert_eq!(m.outline.sections[1].start_line, 5);
        // Join buffer lines back (Backspace at a line
        // start undoes the split; a second join on the
        // next line takes the delta to −1): b displays 4.
        press(&mut m, KeyCode::Backspace);
        assert_eq!(m.edit.as_ref().unwrap().delta(), 0);
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Backspace);
        assert_eq!(m.edit.as_ref().unwrap().delta(), -1);
        assert_eq!(b_text(&m), "4 ▶ | fn b() {");
        // Esc + y discards: numbers snap back to the
        // originals and nothing reached disk.
        press(&mut m, KeyCode::Esc);
        press(&mut m, KeyCode::Char('y'));
        assert!(m.edit.is_none());
        assert_eq!(b_text(&m), "5 ▶ | fn b() {");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn clean_esc_exits_edit_immediately() {
        let (mut m, path) = temp_model("cleanesc", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some());
        press(&mut m, KeyCode::Esc);
        assert!(m.edit.is_none());
        assert!(m.status.is_none());
        assert!(m.cursor_pos.is_none());
        // The selection lands on the edited section's header.
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn dirty_esc_asks_n_keeps_editing_y_discards() {
        let (mut m, path) = temp_model("dirtyesc", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Char('x'));
        let edit = m.edit.as_ref().unwrap();
        assert!(edit.dirty);
        assert!(edit.lines[0].text.starts_with('x'));
        // Esc on a dirty buffer asks instead of exiting.
        press(&mut m, KeyCode::Esc);
        assert!(m.edit.is_some());
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Discard)
        );
        assert!(m.status.as_deref().is_some_and(|s| s.contains("Discard")));
        // `n` returns to editing with the buffer intact.
        press(&mut m, KeyCode::Char('n'));
        let edit = m.edit.as_ref().expect("n keeps editing");
        assert_eq!(edit.pending, None);
        assert!(edit.lines[0].text.starts_with('x'));
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        // Esc again, then `y` discards and exits.
        press(&mut m, KeyCode::Esc);
        press(&mut m, KeyCode::Char('y'));
        assert!(m.edit.is_none());
        assert!(m.status.is_none());
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        // Nothing is ever written in this stage.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    // ----- Step 1 Stage 3: Ctrl+S save path -----

    fn press_ctrl_s(m: &mut Model) {
        let quit = m.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(!quit, "Ctrl+S must not quit");
    }

    #[test]
    fn ctrl_s_with_no_edits_round_trips_crlf_bytes_exactly() {
        let src = "fn a() {\r\n    x();\r\n}\r\n\r\nfn b() {\r\n    y();\r\n}\r\n";
        let (mut m, path) = temp_model("roundtrip", src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some());
        press_ctrl_s(&mut m);
        assert_eq!(std::fs::read(&path).unwrap(), src.as_bytes());
        assert!(m.edit.is_some(), "save-and-stay: still editing");
        assert_eq!(m.status.as_deref(), Some("saved"));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn ctrl_s_preserves_each_lines_own_ending_policy_b() {
        // CRLF file with one LF line (line 2) inside the
        // edited section. Editing that line keeps its LF;
        // a line created by splitting it takes the file's
        // dominant ending (CRLF).
        let src = "fn a() {\r\n    x();\n}\r\n";
        let (mut m, path) = temp_model("policyb", src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Down); // onto the LF line
        press(&mut m, KeyCode::Char('Z')); // edit its text
        press(&mut m, KeyCode::Enter); // split it: tail is a new line
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"fn a() {\r\nZ\n    x();\r\n}\r\n"
        );
        assert!(m.edit.is_some());
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn save_and_stay_clears_dirty_and_a_second_save_lands() {
        let (mut m, path) = temp_model("stay", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Char('x'));
        press_ctrl_s(&mut m);
        let edit = m.edit.as_ref().expect("still editing after save");
        assert_eq!(edit.path, vec![0]);
        assert!(!edit.dirty, "dirty cleared by the fresh buffer");
        assert_eq!(m.status.as_deref(), Some("saved"));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("xfn a() {"));
        // The guard baseline moved to the saved hash: a
        // second immediate save succeeds (it does not
        // refuse), and its edits land too. The fresh
        // buffer's cursor is at (0,0), so `y` lands first.
        press(&mut m, KeyCode::Char('y'));
        press_ctrl_s(&mut m);
        assert!(m.edit.is_some());
        assert_eq!(m.status.as_deref(), Some("saved"));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("yxfn a() {"));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn save_with_more_lines_shifts_following_sections() {
        let (mut m, path) = temp_model("grow", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Split the first line at its start: the buffer
        // gains a line above everything in the section.
        press(&mut m, KeyCode::Enter);
        press_ctrl_s(&mut m);
        assert!(m.edit.is_some(), "still editing the same section");
        assert_eq!(m.edit.as_ref().unwrap().path, vec![0]);
        // b moved from line 5 to line 6, on disk and in
        // the re-parsed outline.
        let disk = std::fs::read_to_string(&path).unwrap();
        assert_eq!(disk.lines().count(), 8);
        assert_eq!(m.outline.sections[1].start_line, 6);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn hash_guard_refuses_then_n_keeps_editing_y_reloads() {
        let (mut m, path) = temp_model("guard", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Char('x'));
        // The file changes on disk mid-edit.
        let external = "fn ext() {\n    z();\n}\n";
        std::fs::write(&path, external).expect("external rewrite");
        press_ctrl_s(&mut m);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        assert!(m.status.as_deref().is_some_and(|s| s.contains("changed on disk")));
        // The buffer was NOT written over the external change.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
        // `n` keeps editing, buffer intact.
        press(&mut m, KeyCode::Char('n'));
        let edit = m.edit.as_ref().expect("n keeps editing");
        assert_eq!(edit.pending, None);
        assert!(edit.lines[0].text.starts_with('x'));
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        // Saving again prompts again (the guard baseline
        // did not move).
        press_ctrl_s(&mut m);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        // `y` reloads: edit closed, model shows the
        // external content.
        press(&mut m, KeyCode::Char('y'));
        assert!(m.edit.is_none());
        assert_eq!(
            m.status.as_deref(),
            Some("reloaded from disk — edits discarded")
        );
        assert!(m.lines.iter().any(|l| l == "fn ext() {"));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn save_of_a_vanishing_section_saves_but_closes_edit() {
        let src = "fn only() {\n    x();\n}\n";
        let (mut m, path) = temp_model("vanish", src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Delete every line's text. (Deleting only the
        // declaration is NOT enough: the fallback producer
        // turns the orphaned body lines into `code`
        // sections, and path [0] would resolve to one of
        // them — verified against the real producer.) A
        // blank file has no sections at all, so the edited
        // section's index-path cannot resolve.
        for (i, len) in ["fn only() {".len(), "    x();".len(), "}".len()]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                press(&mut m, KeyCode::Down);
            }
            for _ in 0..len {
                press(&mut m, KeyCode::Delete);
            }
        }
        press_ctrl_s(&mut m);
        // The file IS saved with the new content…
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "\n\n\n");
        // …but edit mode closed, with the notice.
        assert!(m.edit.is_none());
        assert!(m
            .status
            .as_deref()
            .is_some_and(|s| s.starts_with("saved") && s.contains("no longer exists")));
        assert!(m.selected < m.rows.len());
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    // ----- Step 2 Stage 1: create sessions -----

    /// A create-session model for a path in a fresh temp
    /// sub-directory that does not exist. Returns the model,
    /// the target path (as given on the "command line"), and
    /// the directory (the caller cleans it up).
    fn create_model(name: &str, file_name: &str) -> (Model, std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "gev-step2-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir creates");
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

    #[test]
    fn create_session_opens_in_edit_mode_on_an_empty_buffer_with_badge() {
        let (m, target, dir) = create_model("initial", "draft.rs");
        assert!(m.create);
        assert_eq!(m.path, target.to_string_lossy());
        // Header: the target path as given, plus the badge.
        assert_eq!(
            m.rows[0].text,
            format!("{}  [new file]", target.to_string_lossy())
        );
        assert_eq!(m.rows[0].kind, RowKind::FileHeader);
        // No outline: no sections, no nodes — the whole
        // future file is the buffer.
        assert!(m.outline.sections.is_empty());
        assert!(m.nodes.is_empty());
        // Edit mode is active from the start, on one empty
        // line, cursor at the top, not dirty.
        let edit = m.edit.as_ref().expect("create session opens in edit mode");
        assert_eq!(edit.lines.len(), 1);
        assert_eq!(edit.lines[0].text, "");
        assert_eq!(edit.lines[0].ending, crate::rawfile::Ending::None);
        assert_eq!((edit.cursor_line, edit.cursor_col), (0, 0));
        assert!(!edit.dirty);
        // Synthesised byte defaults: no BOM, and new lines
        // take the OS-conventional ending.
        assert_eq!(edit.dominant, Some(crate::rawfile::default_new_file_ending()));
        let raw = m.raw.as_ref().expect("synthesised raw facts");
        assert!(!raw.bom);
        // Rows: header + the one buffer line; the selection
        // and terminal cursor sit on the buffer line.
        assert_eq!(m.rows.len(), 2);
        assert_eq!(m.rows[1].kind, RowKind::Edit { index: 0 });
        assert_eq!(m.rows[1].text, "1   | ");
        assert_eq!(m.selected, 1);
        assert_eq!(m.cursor_pos.map(|(r, _)| r), Some(1));
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        // Merely opening the session wrote nothing.
        assert!(!target.exists());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_editing_mechanics() {
        let (mut m, target, dir) = create_model("mechanics", "notes.txt");
        // Typing, Enter split, Backspace join: the ordinary
        // Step 1 mechanics, over the whole-file buffer.
        type_str(&mut m, "ab");
        press(&mut m, KeyCode::Enter);
        type_str(&mut m, "cd");
        let edit = m.edit.as_ref().unwrap();
        assert!(edit.dirty);
        assert_eq!(
            edit.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            vec!["ab", "cd"]
        );
        // The split line took the synthesised dominant
        // (OS-conventional) ending; the last line is still
        // unterminated.
        assert_eq!(
            edit.lines[0].ending,
            crate::rawfile::default_new_file_ending()
        );
        assert_eq!(edit.lines[1].ending, crate::rawfile::Ending::None);
        assert_eq!(m.rows.len(), 3, "header + two buffer rows");
        assert!(!target.exists(), "nothing is written before the first save");
        // Backspace at a line start joins back to one line.
        press(&mut m, KeyCode::Home);
        press(&mut m, KeyCode::Backspace);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines.len(), 1);
        assert_eq!(edit.lines[0].text, "abcd");
        assert!(!target.exists());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_rs_buffer_highlights_live_but_txt_stays_plain() {
        use crate::highlight::Group;
        // `.rs`: detection (the loader pipeline's, from the
        // path) yields rust, and the live provider colours
        // the buffer from the first edits.
        let (mut m, _target, dir) = create_model("hl-rs", "code.rs");
        assert_eq!(m.outline.lang, "rust");
        type_str(&mut m, "fn a() {}");
        std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
        m.refresh_rehighlight_if_due();
        let row = m
            .rows
            .iter()
            .find(|r| r.kind == (RowKind::Edit { index: 0 }))
            .expect("buffer row exists");
        assert!(
            row.spans.iter().any(|&(_, _, g)| g == Group::Keyword),
            "rust buffer is highlighted live: {:?}",
            row.spans
        );
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
        // `.txt`: detection yields text — no grammar, so the
        // buffer stays plain but fully editable.
        let (mut m, _target, dir) = create_model("hl-txt", "notes.txt");
        assert_eq!(m.outline.lang, "text");
        type_str(&mut m, "fn a() {}");
        std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
        m.refresh_rehighlight_if_due();
        let row = m
            .rows
            .iter()
            .find(|r| r.kind == (RowKind::Edit { index: 0 }))
            .expect("buffer row exists");
        assert!(row.spans.is_empty(), "text buffer renders plain");
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn a() {}");
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_ps1_buffer_has_no_live_provider() {
        // A `.ps1` create session: detection yields
        // powershell, a fallback language — no live provider
        // is constructed, and the typed buffer renders its
        // at-open spans (none: the file does not exist yet)
        // until the first save re-reads it as a real file.
        let (mut m, _target, dir) = create_model("hl-ps1", "script.ps1");
        assert_eq!(m.outline.lang, "powershell");
        assert!(m.live.is_none());
        type_str(&mut m, "Write-Output \"hi\"");
        std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
        m.refresh_rehighlight_if_due();
        assert!(m.live.is_none());
        let row = m
            .rows
            .iter()
            .find(|r| r.kind == (RowKind::Edit { index: 0 }))
            .expect("buffer row exists");
        assert!(row.spans.is_empty(), "ps1 create buffer renders plain until save");
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "Write-Output \"hi\"");
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_extensionless_path_is_plain_and_editable() {
        let (mut m, target, dir) = create_model("noext", "notes");
        assert_eq!(m.outline.lang, "unknown");
        type_str(&mut m, "hello");
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "hello");
        assert!(!target.exists());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_discard_leaves_no_file_on_disk() {
        let (mut m, target, dir) = create_model("discard", "gone.rs");
        type_str(&mut m, "fn never_saved() {}");
        assert!(m.edit.as_ref().unwrap().dirty);
        // Esc asks first (and does not quit); `n` keeps
        // editing; Esc + `y` discards — which ends the
        // session (there is no view to return to).
        let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!quit);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Discard)
        );
        let quit = m.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(!quit);
        assert!(m.edit.is_some(), "`n` keeps editing");
        let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!quit);
        let quit = m.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(quit, "discarding a create session ends it");
        assert!(m.edit.is_none());
        assert!(!target.exists(), "discard leaves no file on disk");
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn create_session_clean_esc_ends_it_and_leaves_no_file() {
        let (mut m, target, dir) = create_model("cleanesc", "empty.md");
        assert!(!m.edit.as_ref().unwrap().dirty);
        let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(quit, "a clean create buffer's Esc ends the session");
        assert!(m.edit.is_none());
        assert!(!target.exists());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    // ----- Step 2 Stage 2: the first save -----

    #[test]
    fn first_save_writes_exact_bytes_and_lands_in_view_mode_on_the_outline() {
        let (mut m, target, dir) = create_model("firstsave", "draft.rs");
        // Typed with Enter splits: the final Enter is the
        // file's final newline, as typed.
        type_text(&mut m, "fn a() {\n    x();\n}\n");
        assert!(m.edit.as_ref().unwrap().dirty);
        press_ctrl_s(&mut m);
        // The file exists with exactly the typed bytes
        // (LF endings on this platform, no BOM).
        assert_eq!(std::fs::read(&target).unwrap(), b"fn a() {\n    x();\n}\n");
        // The session transitioned to an ordinary view
        // session: no create state, no edit buffer, no
        // `[new file]` badge, `created` status.
        assert!(!m.create);
        assert!(m.edit.is_none());
        assert!(m.live.is_none());
        assert!(m.cursor_pos.is_none());
        assert_eq!(m.status.as_deref(), Some("created"));
        assert!(
            !m.rows[0].text.contains("[new file]"),
            "badge is gone after the first save: {:?}",
            m.rows[0].text
        );
        // Landed on the parsed outline of the new file,
        // selection where a normal open puts it.
        assert_eq!(m.outline.sections.len(), 1);
        assert_eq!(m.lines, vec!["fn a() {", "    x();", "}"]);
        assert_eq!(m.selected, 1);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        // The raw baseline is real now: its hash is the
        // written bytes' hash.
        let raw = m.raw.as_ref().expect("real raw facts after first save");
        assert_eq!(raw.hash, rrg::rules::fnv1a_hex(b"fn a() {\n    x();\n}\n"));
        assert!(!raw.bom);
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn first_save_guard_refuses_when_the_target_appeared_then_dismiss_or_abandon() {
        let (mut m, target, dir) = create_model("guard2", "draft.rs");
        type_str(&mut m, "fn mine() {}");
        // Another process creates the target meanwhile.
        let external = "fn ext() {\n    z();\n}\n";
        std::fs::write(&target, external).expect("external creation");
        press_ctrl_s(&mut m);
        // Refused: nothing written, buffer intact, the
        // reload-style offer is pending.
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        assert!(m
            .status
            .as_deref()
            .is_some_and(|s| s.contains("now exists on disk")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
        assert!(m.create);
        // Dismiss (`n`): keeps editing the unsaved buffer.
        press(&mut m, KeyCode::Char('n'));
        let edit = m.edit.as_ref().expect("dismiss keeps editing");
        assert_eq!(edit.pending, None);
        assert_eq!(edit.lines[0].text, "fn mine() {}");
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        assert!(m.create);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
        // Saving again refuses again; `y` abandons the
        // create buffer and opens the existing file as an
        // ordinary view session.
        press_ctrl_s(&mut m);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        press(&mut m, KeyCode::Char('y'));
        assert!(m.edit.is_none());
        assert!(!m.create, "abandon lands in a normal view session");
        assert_eq!(
            m.status.as_deref(),
            Some("opened the existing file — create buffer discarded")
        );
        assert!(m.lines.iter().any(|l| l == "fn ext() {"));
        assert!(!m.rows[0].text.contains("[new file]"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn first_save_with_a_missing_parent_fails_naming_the_directory() {
        // `new nope/x.rs`: the parent `nope` never exists.
        let dir = std::env::temp_dir().join(format!(
            "gev-step2-missingparent-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let target = dir.join("nope").join("x.rs");
        let display = target.to_string_lossy().into_owned();
        let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
        type_str(&mut m, "hello");
        press_ctrl_s(&mut m);
        // Failure status names the missing directory; no
        // file, no auto-mkdir, buffer intact, still a
        // create session in edit mode.
        let status = m.status.clone().expect("a failure status is shown");
        assert!(
            status.contains("parent directory does not exist") && status.contains("nope"),
            "status names the missing directory: {status}"
        );
        assert!(!target.exists());
        assert!(!dir.join("nope").exists(), "no directory is created");
        assert!(m.create);
        let edit = m.edit.as_ref().expect("still editing after the failure");
        assert_eq!(edit.lines[0].text, "hello");
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn after_the_first_save_the_session_is_an_ordinary_edit_session() {
        let (mut m, target, dir) = create_model("ordinary", "code.rs");
        type_text(&mut m, "fn a() {\n    x();\n}\n");
        press_ctrl_s(&mut m);
        assert_eq!(m.status.as_deref(), Some("created"));
        assert!(m.edit.is_none());
        // Enter the section, edit, Ctrl+S: Step 1's
        // save-and-stay, byte for byte.
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some(), "Enter enters the new file's section");
        press(&mut m, KeyCode::Char('y'));
        press_ctrl_s(&mut m);
        assert!(m.edit.is_some(), "save-and-stay after the transition");
        assert_eq!(m.status.as_deref(), Some("saved"));
        assert_eq!(std::fs::read(&target).unwrap(), b"yfn a() {\n    x();\n}\n");
        // And the hash guard guards it like any opened
        // file: an external change refuses the next save.
        std::fs::write(&target, "fn ext() {}\n").expect("external rewrite");
        press(&mut m, KeyCode::Char('z'));
        press_ctrl_s(&mut m);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        assert!(m
            .status
            .as_deref()
            .is_some_and(|s| s.contains("changed on disk")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "fn ext() {}\n");
        press(&mut m, KeyCode::Char('n'));
        assert!(m.edit.is_some());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn first_save_of_an_untouched_empty_buffer_creates_an_empty_file() {
        let (mut m, target, dir) = create_model("empty", "empty.rs");
        assert!(!m.edit.as_ref().unwrap().dirty, "the buffer is untouched");
        // A non-dirty buffer still saves: the file is created.
        press_ctrl_s(&mut m);
        assert!(target.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"");
        assert!(!m.create);
        assert!(m.edit.is_none());
        assert_eq!(m.status.as_deref(), Some("created"));
        assert!(m.selected < m.rows.len());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn first_save_write_failure_keeps_the_buffer_and_create_state() {
        // The target's parent exists but is a regular
        // file, so the write itself fails (ENOTDIR) even
        // though the parent check passes.
        let dir =
            std::env::temp_dir().join(format!("gev-step2-writefail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "not a directory").expect("blocker file writes");
        let target = blocker.join("x.rs");
        let display = target.to_string_lossy().into_owned();
        let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
        type_str(&mut m, "hi");
        press_ctrl_s(&mut m);
        assert!(
            m.status
                .as_deref()
                .is_some_and(|s| s.starts_with("save failed:")),
            "the write failure surfaces as a status: {:?}",
            m.status
        );
        assert!(m.create);
        let edit = m.edit.as_ref().expect("still editing after the failure");
        assert_eq!(edit.lines[0].text, "hi");
        assert_eq!(
            std::fs::read_to_string(&blocker).unwrap(),
            "not a directory"
        );
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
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

    #[test]
    fn clip_marker_absent_when_the_line_fits() {
        let row = plain_row("abc", RowKind::RootLine { line_no: 1 });
        let marked = with_clip_marker(&row, 10);
        assert!(matches!(marked, Cow::Borrowed(_)), "no copy, no marker");
        assert_eq!(marked.text, "abc");
    }

    #[test]
    fn clip_marker_absent_when_the_line_exactly_fills_the_width() {
        // Exactly at the width is NOT clipped: the boundary
        // case — every glyph is visible, so no marker.
        let row = plain_row(
            "abcde",
            RowKind::Body {
                line_no: 1,
                owner: vec![0],
            },
        );
        let marked = with_clip_marker(&row, 5);
        assert!(matches!(marked, Cow::Borrowed(_)));
        assert_eq!(marked.text, "abcde");
    }

    #[test]
    fn clip_marker_replaces_the_last_visible_cell_when_one_over() {
        // One cell over the width IS clipped: the marker
        // takes the last visible cell, the row's display
        // width is exactly the frame width, and the model
        // row itself is untouched.
        let row = plain_row(
            "abcdef",
            RowKind::Body {
                line_no: 1,
                owner: vec![0],
            },
        );
        let marked = with_clip_marker(&row, 5);
        assert_eq!(marked.text, "abcd…");
        assert_eq!(row.text, "abcdef", "the model row never changes");
    }

    #[test]
    fn clip_marker_on_a_section_header_row() {
        let row = plain_row(
            "1 ▶ | a very long section description here",
            RowKind::Section {
                head: vec![0],
                depth: 1,
            },
        );
        let marked = with_clip_marker(&row, 20);
        assert_eq!(marked.text, "1 ▶ | a very long s…");
        assert_eq!(marked.text.chars().count(), 20);
    }

    #[test]
    fn clip_marker_on_a_root_line_row() {
        let row = plain_row(
            "7   | a root line that runs well past the frame edge",
            RowKind::RootLine { line_no: 7 },
        );
        let marked = with_clip_marker(&row, 16);
        assert_eq!(marked.text, "7   | a root li…");
        assert_eq!(marked.text.chars().count(), 16);
    }

    #[test]
    fn clip_marker_never_splits_a_wide_glyph_at_the_boundary() {
        // 文 is two cells wide. At width 5 the first 文 fits
        // whole before the marker's cell; the second would
        // straddle the boundary and is dropped whole.
        let row = plain_row("ab文文x", RowKind::RootLine { line_no: 1 });
        let marked = with_clip_marker(&row, 5);
        assert_eq!(marked.text, "ab文…");
        // A wide glyph starting in the last kept cell leaves
        // a one-cell gap: it is padded, so the marker still
        // lands exactly in the last visible cell.
        let row = plain_row("abc文x", RowKind::RootLine { line_no: 1 });
        let marked = with_clip_marker(&row, 5);
        assert_eq!(marked.text, "abc …");
    }

    #[test]
    fn clip_marker_clamps_highlight_spans_to_the_kept_prefix() {
        use crate::highlight::Group;
        let mut row = plain_row(
            "abcdefghij",
            RowKind::Body {
                line_no: 1,
                owner: vec![0],
            },
        );
        row.spans = vec![
            (1, 3, Group::Keyword),  // fully kept
            (3, 9, Group::String),   // crosses the boundary: clamped
            (8, 10, Group::Comment), // past the boundary: dropped
        ];
        let marked = with_clip_marker(&row, 6);
        assert_eq!(marked.text, "abcde…");
        assert_eq!(
            marked.spans,
            vec![(1, 3, Group::Keyword), (3, 5, Group::String)]
        );
        // The marked row still renders through `row_line`
        // without panicking on its span slicing.
        let line = row_line(&marked, false, &Theme::built_in());
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered, "abcde…");
    }

    // ----- Editing fine-tuning: Shift+arrow selection -----

    fn press_shift(m: &mut Model, code: KeyCode) {
        let quit = m.handle_key(KeyEvent::new(code, KeyModifiers::SHIFT));
        assert!(!quit, "shift+{code:?} must not quit");
    }

    #[test]
    fn row_line_reverses_exactly_the_rows_selection_range() {
        use ratatui::style::Modifier;

        use crate::highlight::Group;

        let mut row = plain_row("hello world", RowKind::Edit { index: 0 });
        row.spans = vec![(0, 5, Group::Keyword)];
        row.reversed = Some((3, 8));
        let line = row_line(&row, false, &Theme::built_in());
        // The keyword run is cut at the overlay boundary,
        // and REVERSED covers exactly chars 3..8 — over
        // the styled run and the plain run alike.
        let runs: Vec<(&str, bool)> = line
            .spans
            .iter()
            .map(|s| {
                (
                    s.content.as_ref(),
                    s.style.add_modifier.contains(Modifier::REVERSED),
                )
            })
            .collect();
        assert_eq!(
            runs,
            vec![
                ("hel", false),
                ("lo", true),
                (" wo", true),
                ("rld", false),
            ]
        );
    }

    #[test]
    fn row_line_selection_reversal_keeps_a_backgrounded_spans_background() {
        use ratatui::style::{Color, Modifier};

        use crate::highlight::Group;

        // A theme whose keyword style carries a background.
        let loaded_theme = crate::theme::load_from_str(
            "[highlight]\nkeyword = { color = \"dark-gray\", background = \"#1a1a2e\" }\n",
            None,
        );
        let mut row = plain_row(
            "hello world",
            RowKind::Body {
                line_no: 1,
                owner: vec![0],
            },
        );
        row.spans = vec![(0, 5, Group::Keyword)];
        let line = row_line(&row, true, &loaded_theme.theme);
        // The selected keyword run keeps its fg and bg, with
        // REVERSED added over them.
        let keyword = &line.spans[0];
        assert_eq!(keyword.content.as_ref(), "hello");
        assert_eq!(keyword.style.fg, Some(Color::DarkGray));
        assert_eq!(keyword.style.bg, Some(Color::Rgb(0x1a, 0x1a, 0x2e)));
        assert!(keyword.style.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn shift_arrows_extend_typing_replaces_and_save_is_byte_exact() {
        let (mut m, path) = temp_model("seltype", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Select "fn" (the buffer cursor starts at (0,0)).
        press_shift(&mut m, KeyCode::Right);
        press_shift(&mut m, KeyCode::Right);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
        assert!(!edit.dirty, "selecting is not a mutation");
        // The rendered edit row carries the overlay on
        // exactly those cells (prefix is 6 chars here).
        let edit_row = m
            .rows
            .iter()
            .find(|r| matches!(r.kind, RowKind::Edit { index: 0 }))
            .expect("the buffer's first row renders");
        assert_eq!(edit_row.reversed, Some((6, 8)));
        // Typing replaces the selection.
        press(&mut m, KeyCode::Char('F'));
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, "F a() {");
        assert!(!edit.has_selection());
        // And the save lands byte-exact.
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"F a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
        );
        // Save-and-stay continues on a FRESH buffer: the
        // selection does not survive the refresh.
        let edit = m.edit.as_ref().expect("still editing after save");
        assert!(!edit.has_selection());
        assert_eq!(m.status.as_deref(), Some("saved"));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn shift_down_selects_across_lines_and_backspace_deletes_the_range() {
        let (mut m, path) = temp_model("seldel", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Shift+Down extends by a display row (no wrap in
        // this harness: a display row is a line) — the
        // selection covers line 0 and its line break.
        press_shift(&mut m, KeyCode::Down);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.selection_range(), Some(((0, 0), (1, 0))));
        // Backspace removes the whole range, not one char:
        // line 1's text becomes the buffer's first line.
        press(&mut m, KeyCode::Backspace);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, "    x();");
        assert!(!edit.has_selection());
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"    x();\n}\n\nfn b() {\n    y();\n}\n"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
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

    #[test]
    fn ctrl_shift_arrows_select_words_ctrl_backspace_deletes_and_save_is_byte_exact() {
        let (mut m, path) = temp_model("wordops", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Buffer line 0 is "fn a() {": Ctrl+Shift+Right
        // from its start selects exactly "fn".
        press_ctrl_shift(&mut m, KeyCode::Right);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
        assert!(!edit.dirty, "word-selecting is not a mutation");
        // Plain Ctrl+Right collapses the selection and
        // moves by words: "a" ends at col 4.
        press_ctrl(&mut m, KeyCode::Right);
        let edit = m.edit.as_ref().unwrap();
        assert!(!edit.has_selection());
        assert_eq!((edit.cursor_line, edit.cursor_col), (0, 4));
        // Ctrl+Backspace (crossterm form: Backspace with
        // CONTROL) deletes back to the word-left target:
        // from just after "a" that is the word's start, so
        // exactly "a" goes.
        press_ctrl(&mut m, KeyCode::Backspace);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, "fn () {");
        assert_eq!((edit.cursor_line, edit.cursor_col), (0, 3));
        assert!(edit.dirty);
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"fn () {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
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

    #[test]
    fn mouse_click_places_the_cursor_collapses_and_typing_lands_there() {
        let (mut m, path) = temp_model("mousetype", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport(&mut m, 80, 24, 0);
        // A keyboard selection first: the click must collapse it.
        press_shift(&mut m, KeyCode::Right);
        press_shift(&mut m, KeyCode::Right);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (0, 2)))
        );
        // Buffer line 1 ("    x();") renders on row 2; its
        // 'x' sits at display col 12 (prefix 8 + 4 spaces).
        mouse_down(&mut m, 12, 2);
        mouse_up(&mut m, 12, 2);
        assert_eq!(edit_cursor(&m), (1, 4));
        assert!(!m.edit.as_ref().unwrap().has_selection());
        assert!(!m.edit.as_ref().unwrap().dirty, "a click is not a mutation");
        // Typing lands at the clicked position, and the
        // save is byte-exact.
        press(&mut m, KeyCode::Char('y'));
        assert_eq!(m.edit.as_ref().unwrap().lines[1].text, "    yx();");
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"fn a() {\n    yx();\n}\n\nfn b() {\n    y();\n}\n"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_presses_off_the_block_are_ignored_and_below_the_content_clamps_to_the_end() {
        let (mut m, path) = temp_model("mouseignore", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport(&mut m, 80, 24, 0);
        mouse_down(&mut m, 12, 2);
        mouse_up(&mut m, 12, 2);
        assert_eq!(edit_cursor(&m), (1, 4));
        // The file header (row 0): ignored.
        mouse_down(&mut m, 6, 0);
        mouse_up(&mut m, 6, 0);
        assert_eq!(edit_cursor(&m), (1, 4));
        // The next section's title row: ignored — no fold
        // toggle, no cursor move (edit mode never folds).
        let b_row = m
            .rows
            .iter()
            .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
            .expect("section b's title row is visible below the buffer");
        let rows_before = m.rows.len();
        mouse_down(&mut m, 6, b_row as u16);
        mouse_up(&mut m, 6, b_row as u16);
        assert_eq!(edit_cursor(&m), (1, 4));
        assert_eq!(m.rows.len(), rows_before);
        // The status line (the viewport's last row): ignored.
        mouse_down(&mut m, 6, 23);
        mouse_up(&mut m, 6, 23);
        assert_eq!(edit_cursor(&m), (1, 4));
        // Blank space below the last model row, inside the
        // viewport: clamps to the buffer's end (the
        // trailing blank line, index 3).
        mouse_down(&mut m, 6, 10);
        mouse_up(&mut m, 6, 10);
        assert_eq!(edit_cursor(&m), (3, 0));
        assert!(!m.edit.as_ref().unwrap().dirty);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_drag_selects_across_lines_and_release_ends_the_drag() {
        let (mut m, path) = temp_model("mousedrag", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport(&mut m, 80, 24, 0);
        // Press at line 0's first cell (row 1, col 6), drag
        // into line 1 (row 2; col 10 is char 2 of it).
        mouse_down(&mut m, 6, 1);
        mouse_drag(&mut m, 10, 2);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (1, 2)))
        );
        // Dragging back shrinks the selection to the pointer.
        mouse_drag(&mut m, 7, 1);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (0, 1)))
        );
        mouse_up(&mut m, 7, 1);
        // A drag event with no press behind it does nothing.
        mouse_drag(&mut m, 12, 2);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (0, 1)))
        );
        let edit = m.edit.as_ref().unwrap();
        assert!(!edit.dirty, "dragging is selection state");
        assert_eq!(edit.version, 0);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_drag_across_a_wrap_boundary_selects_into_the_same_line() {
        let src = "fn abcdefghij() {\n    x();\n}\n";
        let (mut m, path) = temp_model("mousewrap", src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // 16 columns: line 0 (18 chars, prefix 6) wraps
        // into segments [0,10) and [10,18) on two rows.
        set_viewport(&mut m, 16, 12, 0);
        let block = m
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::Edit { .. }))
            .expect("the edit block renders");
        mouse_down(&mut m, 6, block as u16);
        // The continuation row, 5 cells into the segment:
        // char 10 + 5 = 15 of the same logical line.
        mouse_drag(&mut m, 11, (block + 1) as u16);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (0, 15)))
        );
        mouse_up(&mut m, 11, (block + 1) as u16);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_double_click_selects_the_word_then_the_punct_run() {
        let (mut m, path) = temp_model("mousedbl", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport(&mut m, 80, 24, 0);
        // "fn a() {": 'a' is char 3 -> display col 9, row 1.
        // Two presses on the same cell, back to back.
        mouse_down(&mut m, 9, 1);
        mouse_up(&mut m, 9, 1);
        mouse_down(&mut m, 9, 1);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 3), (0, 4))),
            "double-click selects exactly the word"
        );
        mouse_up(&mut m, 9, 1);
        // Typing replaces the mouse-made selection.
        press(&mut m, KeyCode::Char('z'));
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn z() {");
        // The Punct run "()" (chars 4..6): double-click on
        // its first cell (display col 10).
        mouse_down(&mut m, 10, 1);
        mouse_up(&mut m, 10, 1);
        mouse_down(&mut m, 10, 1);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 4), (0, 6)))
        );
        mouse_up(&mut m, 10, 1);
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"fn z() {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_wheel_scrolls_the_edit_viewport_without_moving_the_cursor() {
        let src = format!("fn a() {{\n{}}}", "    x();\n".repeat(20));
        let (mut m, path) = temp_model("mousewheel", &src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport(&mut m, 80, 5, 0);
        m.scroll = 0; // edit entry left it at 1 (unit-height viewport then)
        mouse(&mut m, MouseEventKind::ScrollDown, 10, 2);
        assert_eq!(m.scroll, 3, "the wheel scrolls by display rows");
        assert_eq!(
            edit_cursor(&m),
            (0, 0),
            "the cursor does not follow the wheel"
        );
        assert!(!m.edit.as_ref().unwrap().has_selection());
        mouse(&mut m, MouseEventKind::ScrollUp, 10, 2);
        assert_eq!(m.scroll, 0);
        assert!(!m.edit.as_ref().unwrap().dirty);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_drag_past_the_viewport_edge_auto_scrolls_one_row_per_event() {
        let src = format!("fn a() {{\n{}}}", "    x();\n".repeat(20));
        let (mut m, path) = temp_model("mouseedge", &src);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // A 5-row viewport at y=5; the status line takes
        // its last row, so 4 content rows are visible.
        set_viewport(&mut m, 80, 5, 5);
        // (Edit entry left the scroll at 1: its viewport
        // was unit-height at that point.)
        m.scroll = 0;
        // Press on the first buffer row (row index 1,
        // screen row 5 + 1).
        mouse_down(&mut m, 6, 6);
        assert_eq!(edit_cursor(&m), (0, 0));
        // Drag below the viewport: one row of scroll, and
        // the active end lands on the last visible buffer
        // row (row index 4 = buffer line 3).
        mouse_drag(&mut m, 6, 10);
        assert_eq!(m.scroll, 1);
        assert_eq!(
            m.edit.as_ref().unwrap().selection_range(),
            Some(((0, 0), (3, 0)))
        );
        // Drag above the viewport: scrolls back, and the
        // active end returns to the first visible buffer
        // row — the selection empties onto the anchor.
        mouse_drag(&mut m, 6, 4);
        assert_eq!(m.scroll, 0);
        assert_eq!(edit_cursor(&m), (0, 0));
        assert!(!m.edit.as_ref().unwrap().has_selection());
        mouse_up(&mut m, 6, 4);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn mouse_click_works_in_a_create_session() {
        let path =
            std::env::temp_dir().join(format!("gev-mouse-create-{}.rs", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let display = path.to_string_lossy().into_owned();
        let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
        set_viewport(&mut m, 80, 24, 0);
        type_str(&mut m, "fn x() {}");
        // Click before 'x' (char 3 -> display col 9, row 1)
        // and type: the insertion lands at the click.
        mouse_down(&mut m, 9, 1);
        mouse_up(&mut m, 9, 1);
        assert_eq!(edit_cursor(&m), (0, 3));
        press(&mut m, KeyCode::Char('y'));
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn yx() {}");
        let _ = std::fs::remove_file(&path);
    }

    // ----- Editing fine-tuning, item 4: clipboard -----

    #[test]
    fn ctrl_c_copies_without_touching_the_buffer_dirty_state_or_selection() {
        let (mut m, path) = temp_model("clipcopy", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press_shift(&mut m, KeyCode::Right);
        press_shift(&mut m, KeyCode::Right);
        let before = m.edit.as_ref().unwrap();
        assert_eq!(before.selection_range(), Some(((0, 0), (0, 2))));
        assert!(!before.dirty);
        assert_eq!(before.version, 0);

        press_ctrl(&mut m, KeyCode::Char('c'));

        let edit = m.edit.as_ref().expect("Ctrl+C stays in edit mode");
        assert_eq!(edit.pending, None, "Ctrl+C must not start the discard flow");
        assert_eq!(edit.lines[0].text, "fn a() {");
        assert!(!edit.dirty);
        assert_eq!(edit.version, 0);
        assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
        assert_eq!(m.status.as_deref(), Some("copied 2 chars"));
        assert_eq!(
            m.take_clipboard_osc52().as_deref(),
            Some("\x1b]52;c;Zm4=\x07")
        );
        assert_eq!(m.take_clipboard_osc52(), None, "the payload is taken once");
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn copy_and_cut_with_no_selection_are_status_noops() {
        let (mut m, path) = temp_model("clipnone", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
            press_ctrl(&mut m, code);
            let edit = m.edit.as_ref().unwrap();
            assert_eq!(edit.lines[0].text, "fn a() {");
            assert!(!edit.dirty);
            assert_eq!(edit.version, 0);
            assert_eq!(edit.pending, None);
            assert_eq!(m.status.as_deref(), Some("nothing selected"));
            assert_eq!(m.take_clipboard_osc52(), None);
        }
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn ctrl_x_cuts_with_one_bump_and_the_save_is_byte_exact() {
        let (mut m, path) = temp_model("clipcut", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press_shift(&mut m, KeyCode::Right);
        press_shift(&mut m, KeyCode::Right);

        press_ctrl(&mut m, KeyCode::Char('x'));

        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, " a() {");
        assert!(edit.dirty);
        assert_eq!(edit.version, 1, "the cut is one mutation");
        assert!(!edit.has_selection());
        assert_eq!(m.status.as_deref(), Some("cut 2 chars"));
        assert_eq!(
            m.take_clipboard_osc52().as_deref(),
            Some("\x1b]52;c;Zm4=\x07")
        );
        press_ctrl_s(&mut m);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b" a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn view_mode_esc_quits_and_ctrl_c_is_a_noop() {
        let mut m = two_root_model();
        let quit = m.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!quit, "view-mode Ctrl+C no longer quits");
        assert!(
            !m.compact,
            "view-mode Ctrl+C must not reach the plain-c arm"
        );
        assert!(m.edit.is_none());
        let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(quit, "view-mode Esc quits like q");
    }

    #[test]
    fn clipboard_keys_are_inert_while_a_reload_confirmation_is_pending() {
        let (mut m, path) = temp_model("clipreloadpending", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press_shift(&mut m, KeyCode::Right);
        press(&mut m, KeyCode::Char('x'));
        std::fs::write(&path, "fn ext() {\n    z();\n}\n").expect("external rewrite");
        press_ctrl_s(&mut m);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Reload)
        );
        let status = m.status.clone();
        for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
            press_ctrl(&mut m, code);
            let edit = m.edit.as_ref().unwrap();
            assert_eq!(edit.pending, Some(crate::edit::Pending::Reload));
            assert_eq!(m.status, status, "an inert key must not dismiss the offer");
            assert!(edit.lines[0].text.starts_with('x'));
            assert_eq!(m.take_clipboard_osc52(), None);
        }
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn clipboard_keys_are_inert_while_a_discard_confirmation_is_pending() {
        let (mut m, path) = temp_model("clipdiscardpending", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Char('x'));
        press(&mut m, KeyCode::Esc);
        assert_eq!(
            m.edit.as_ref().unwrap().pending,
            Some(crate::edit::Pending::Discard)
        );
        for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
            press_ctrl(&mut m, code);
            let edit = m.edit.as_ref().unwrap();
            assert_eq!(edit.pending, Some(crate::edit::Pending::Discard));
            assert!(edit.lines[0].text.starts_with('x'));
            assert_eq!(m.take_clipboard_osc52(), None);
        }
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn clipboard_works_the_same_in_a_create_session() {
        let (mut m, target, dir) = create_model("clipboard", "notes.txt");
        type_str(&mut m, "abc");
        press(&mut m, KeyCode::Home);
        press_shift(&mut m, KeyCode::Right);
        press_shift(&mut m, KeyCode::Right);
        press_ctrl(&mut m, KeyCode::Char('c'));
        assert_eq!(m.status.as_deref(), Some("copied 2 chars"));
        assert_eq!(
            m.take_clipboard_osc52().as_deref(),
            Some("\x1b]52;c;YWI=\x07")
        );
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "abc");
        press_ctrl(&mut m, KeyCode::Char('x'));
        assert_eq!(m.status.as_deref(), Some("cut 2 chars"));
        assert_eq!(
            m.take_clipboard_osc52().as_deref(),
            Some("\x1b]52;c;YWI=\x07")
        );
        assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "c");
        assert!(m.create);
        assert!(
            !target.exists(),
            "clipboard operations never write the file"
        );
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn bracketed_paste_event_text_is_inserted_as_text() {
        let (mut m, path) = temp_model("clippaste", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        m.handle_paste("X\r\nY");
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, "X");
        assert_eq!(edit.lines[1].text, "Yfn a() {");
        assert!(edit.dirty);
        std::fs::remove_file(&path).expect("temp file is cleaned up");

        // Outside edit mode a paste event changes nothing.
        let mut view = two_root_model();
        let rows_before = view.rows.clone();
        view.handle_paste("ignored");
        assert_eq!(view.rows, rows_before);
        assert!(view.status.is_none());
    }

    // ----- Chrome pass stage 2: framed rendering + footer -----

    fn line_text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn desired_height_chrome_off_matches_the_old_formula_and_framed_adds_chrome() {
        let mut m = two_root_model(); // 4 rows, no status
        m.term_size = (80, 42);
        // Framed default: (4 - 1 header) + 2 border + 1 footer (hints on).
        assert_eq!(m.desired_height(), 6);
        // A status message reuses the footer row: no extra height.
        m.status = Some("saved".to_string());
        assert_eq!(m.desired_height(), 6);
        // Chrome-off: exactly the old formula.
        m.theme = chrome_off_theme().theme;
        assert_eq!(m.desired_height(), 5, "rows + 1 for the status");
        m.status = None;
        assert_eq!(m.desired_height(), 4, "rows, no status, no footer");
        // Chrome-off edit mode: EDIT_HINT still occupies its row.
        let (mut m, path) = temp_model("chromeheight", TWO_ROOT_SRC);
        m.theme = chrome_off_theme().theme;
        m.term_size = (80, 42);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
        let expected = (m.rows.len() as u16 + 1).min(m.cap());
        assert_eq!(m.desired_height(), expected);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn first_rendered_index_skips_the_header_only_when_framed_at_the_top() {
        let mut m = two_root_model();
        assert!(m.framed());
        m.scroll = 0;
        assert_eq!(m.first_rendered_index(), 1);
        m.scroll = 3;
        assert_eq!(m.first_rendered_index(), 3);
        m.theme = chrome_off_theme().theme;
        m.scroll = 0;
        assert_eq!(m.first_rendered_index(), 0);
        m.scroll = 3;
        assert_eq!(m.first_rendered_index(), 3);
    }

    #[test]
    fn footer_view_badges_carry_the_position_indicator_right_aligned() {
        use ratatui::style::Color;
        let mut m = two_root_model();
        // Width 110: with the `m comments`, `/ find` and
        // `a ask` badges added, the nine view badges
        // total 90 cells, and at narrower widths the
        // position indicator no longer fits beside
        // them — it yields, by the footer's designed
        // overflow rule. The indicator's right-alignment
        // is what this test pins, so it runs at a width
        // where it fits.
        let line = m.footer_line(110);
        let text = line_text(&line);
        assert!(text.starts_with(" ←/→ fold "), "badges first: {text:?}");
        for badge in [" Enter edit ", " / find ", " a ask ", " Ctrl+S save ", " c compact ", " m comments ", " q quit "] {
            assert!(text.contains(badge), "badge {badge:?} in {text:?}");
        }
        assert!(text.ends_with("line 1 / 7"), "indicator last: {text:?}");
        assert_eq!(UnicodeWidthStr::width(text.as_str()), 110);
        // Badge styling: black on the accent colour. The
        // badge is three spans now (pad, key, label); with
        // no segment overrides all three carry that style.
        for (i, segment) in [" ", "←/→", " fold "].iter().enumerate() {
            let span = &line.spans[i];
            assert_eq!(span.content.as_ref(), *segment);
            assert_eq!(span.style.fg, Some(Color::Black));
            assert_eq!(span.style.bg, Some(Color::LightBlue));
        }
        // After navigating to b's title (source line 5) the
        // indicator follows the selection.
        select_section(&mut m, &[1]);
        let text = line_text(&m.footer_line(110));
        assert!(text.ends_with("line 5 / 7"), "indicator follows: {text:?}");
    }

    #[test]
    fn footer_status_message_takes_the_footer_over_badges() {
        let mut m = two_root_model();
        m.status = Some("saved".to_string());
        let text = line_text(&m.footer_line(80));
        assert!(text.starts_with("saved"), "status first: {text:?}");
        assert!(!text.contains("fold"), "no badges under a message: {text:?}");
        assert!(text.ends_with("line 1 / 7"));
        assert_eq!(UnicodeWidthStr::width(text.as_str()), 80);
        // A narrow footer drops the indicator, not the status.
        let text = line_text(&m.footer_line(10));
        assert_eq!(text, "saved");
    }

    #[test]
    fn footer_edit_badges_and_position_follow_the_buffer_cursor() {
        let (mut m, path) = temp_model("chromefooter", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        // Status is EDIT_HINT, which is the hint state, not
        // a message: the edit-mode badges show instead.
        let text = line_text(&m.footer_line(80));
        for badge in [" Ctrl+S save ", " Esc discard ", " Ctrl+C copy ", " Ctrl+X cut "] {
            assert!(text.contains(badge), "badge {badge:?} in {text:?}");
        }
        assert!(!text.contains("fold"));
        assert!(text.ends_with("line 1 / 7"), "cursor on line 1: {text:?}");
        press(&mut m, KeyCode::Down);
        let text = line_text(&m.footer_line(80));
        assert!(text.ends_with("line 2 / 7"), "cursor on line 2: {text:?}");
        std::fs::remove_file(&path).expect("temp file is cleaned up");
        // Create session: the total is the buffer's line count.
        let (mut m, target, dir) = create_model("chromepos", "draft.rs");
        type_text(&mut m, "ab\ncd");
        let text = line_text(&m.footer_line(80));
        assert!(text.ends_with("line 2 / 2"), "create total: {text:?}");
        assert!(!target.exists());
        std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    }

    #[test]
    fn footer_badges_with_no_hint_overrides_render_exactly_as_before() {
        // The chrome-pass equivalence, one level down:
        // with no hint_key / hint_label / hint_labels in
        // the theme, the segmented badges produce the same
        // text as the old single-string badges, and every
        // badge cell carries the one badge style.
        let m = two_root_model();
        // Width 110, as in the indicator test above: the
        // nine badges leave no room for the indicator
        // at 80 (or at 100, since the `a ask` badge).
        let line = m.footer_line(110);
        let text = line_text(&line);
        let old_badges = " ←/→ fold  Enter edit  / find  a ask  Ctrl+S save  c compact  m comments  t theme  q quit ";
        assert!(text.starts_with(old_badges), "badge text: {text:?}");
        assert!(text.ends_with("line 1 / 7"));
        assert_eq!(UnicodeWidthStr::width(text.as_str()), 110);
        let badge_style = ratatui::style::Style::default()
            .fg(ratatui::style::Color::Black)
            .bg(ratatui::style::Color::LightBlue);
        // Nine badges × three spans (pad, key, label), all
        // in the badge style; only the alignment pad and
        // the indicator are unstyled.
        let styled: Vec<_> = line
            .spans
            .iter()
            .filter(|s| s.style.bg == Some(ratatui::style::Color::LightBlue))
            .collect();
        assert_eq!(styled.len(), 27);
        assert!(styled.iter().all(|s| s.style == badge_style));
        // A model whose theme came from an empty file
        // (no overrides anywhere) renders the identical
        // line, spans included.
        let mut m2 = two_root_model();
        m2.theme = crate::theme::load_from_str("", None).theme;
        assert_eq!(m2.footer_line(110), line);
    }

    #[test]
    fn footer_hint_segments_take_theme_styles_and_renamed_labels() {
        use ratatui::style::{Color, Modifier};
        let mut m = two_root_model();
        m.theme = crate::theme::load_from_str(
            "[ui]\nhint_key = { color = \"white\", bold = true }\nhint_label = \"red\"\n[ui.hint_labels]\nquit = \"exit\"\nfold = \"\"\n",
            None,
        )
        .theme;
        // Width 100, as in the indicator test above: the
        // eight badges leave no room for the indicator
        // at 80.
        let line = m.footer_line(100);
        let text = line_text(&line);
        // The renamed label shows; the hidden one is gone
        // (its key and padding remain).
        assert!(text.contains(" q exit "), "renamed quit: {text:?}");
        assert!(!text.contains("fold"), "fold label hidden: {text:?}");
        assert!(text.contains(" ←/→ "), "fold key stays: {text:?}");
        assert!(text.ends_with("line 1 / 7"));
        // The key segment: white + bold over the badge's
        // black-on-accent base (the bg survives the patch).
        let key = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == "Ctrl+S")
            .expect("the save key is its own span");
        assert_eq!(key.style.fg, Some(Color::White));
        assert_eq!(key.style.bg, Some(Color::LightBlue));
        assert!(key.style.add_modifier.contains(Modifier::BOLD));
        // The label segment: red, no bold.
        let label = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == " save ")
            .expect("the save label is its own span");
        assert_eq!(label.style.fg, Some(Color::Red));
        assert_eq!(label.style.bg, Some(Color::LightBlue));
        assert!(!label.style.add_modifier.contains(Modifier::BOLD));
        // The padding keeps the unpatched badge style.
        let pad = &line.spans[0];
        assert_eq!(pad.content.as_ref(), " ");
        assert_eq!(pad.style.fg, Some(Color::Black));
    }

    #[test]
    fn footer_edit_hints_rename_by_the_same_ids() {
        let (mut m, path) = temp_model("hintrename", TWO_ROOT_SRC);
        m.theme = crate::theme::load_from_str(
            "[ui.hint_labels]\ndiscard = \"drop\"\n",
            None,
        )
        .theme;
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        let text = line_text(&m.footer_line(80));
        assert!(text.contains(" Esc drop "), "renamed discard: {text:?}");
        assert!(!text.contains("discard"));
        // Untouched hints keep their built-in labels.
        assert!(text.contains(" Ctrl+C copy "));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn footer_hint_ids_are_the_themes_known_ids() {
        // Every id the footer can render is one the theme
        // parser accepts in [ui.hint_labels] — the two
        // lists cannot drift apart silently.
        for &(id, _, _) in VIEW_HINTS.iter().chain(EDIT_HINTS.iter()) {
            assert!(crate::theme::HINT_IDS.contains(&id), "hint id {id}");
        }
    }

    #[test]
    fn footer_hints_off_in_edit_mode_is_the_plain_edit_hint_line() {
        let (mut m, path) = temp_model("chromeplain", TWO_ROOT_SRC);
        m.theme = chrome_off_theme().theme;
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.has_footer_row(), "the plain hint still occupies a row");
        assert!(!m.footer_active(), "no message and hints off");
        assert_eq!(
            line_text(&m.footer_line(80)),
            crate::edit::EDIT_HINT,
            "exactly the pre-chrome status line, no indicator"
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn framed_mouse_click_toggles_the_section_under_the_inset_and_ignores_chrome() {
        let mut m = two_root_model();
        set_viewport_framed(&mut m, 80, 24, 0);
        // Rows on screen: border/title row 0, a at 1, the
        // root line at 2, b at 3, footer at 22, bottom
        // border at 23.
        let rows_before = m.rows.len();
        for row in [0u16, 22, 23] {
            mouse_down(&mut m, 2, row);
            mouse_up(&mut m, 2, row);
            assert_eq!(m.rows.len(), rows_before, "click on chrome row {row} does nothing");
            assert!(m.expanded.is_empty());
        }
        // Clicking b's title (screen row 3) selects and expands it.
        mouse_down(&mut m, 2, 3);
        mouse_up(&mut m, 2, 3);
        assert_eq!(selected_section_head(&m), Some(vec![1]));
        assert!(m.expanded.contains(&vec![1]));
        assert!(m.rows.len() > rows_before, "b's body lines appear");
    }

    #[test]
    fn framed_edit_mouse_click_maps_through_the_border_inset() {
        let (mut m, path) = temp_model("chromemouse", TWO_ROOT_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        set_viewport_framed(&mut m, 80, 24, 0);
        // The top border row is not content.
        mouse_down(&mut m, 13, 0);
        mouse_up(&mut m, 13, 0);
        assert_eq!(edit_cursor(&m), (0, 0));
        // Buffer line 1 renders on screen row 2 (content
        // starts at y=1 with row index 1); its 'x' is at
        // content col 12, i.e. screen col 13 with the inset.
        mouse_down(&mut m, 13, 2);
        mouse_up(&mut m, 13, 2);
        assert_eq!(edit_cursor(&m), (1, 4));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn row_line_accents_only_the_fold_marker_before_the_bar() {
        use ratatui::style::Color;
        let row = plain_row("1 ▶ | fn a() {", RowKind::Section { head: vec![0], depth: 1 });
        let line = row_line(&row, false, &Theme::built_in());
        let marker = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == "▶")
            .expect("the marker is its own run");
        assert_eq!(marker.style.fg, Some(Color::LightBlue));
        // A ▶ after the `|` is content, not a marker: no accent.
        let row = plain_row("1   | x ▶ y", RowKind::RootLine { line_no: 1 });
        let line = row_line(&row, false, &Theme::built_in());
        assert!(line
            .spans
            .iter()
            .all(|s| s.style.fg != Some(Color::LightBlue)));
    }

    #[test]
    fn truncate_middle_keeps_both_ends() {
        assert_eq!(truncate_middle("short", 10), "short");
        assert_eq!(truncate_middle("abcdefghij", 5), "ab…ij");
        assert_eq!(truncate_middle("abcdefghij", 1), "…");
        assert_eq!(truncate_middle("abcdefghij", 0), "");
    }

    fn draw_text(m: &mut Model, w: u16, h: u16) -> Vec<String> {
        use ratatui::backend::TestBackend;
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

    #[test]
    fn chrome_off_draw_is_the_legacy_frame() {
        let mut m = two_root_model();
        m.theme = chrome_off_theme().theme;
        let lines = draw_text(&mut m, 20, 4);
        assert_eq!(
            lines,
            vec!["two.rs", "1 ▶ | fn a() {", "4   |", "5 ▶ | fn b() {"]
        );
    }

    #[test]
    fn framed_draw_puts_the_header_in_the_title_and_badges_in_the_footer() {
        let mut m = two_root_model();
        // Width 110 (was 100, was 80): the `m comments`
        // and `a ask` badges leave no room for the footer
        // position indicator at narrower framed widths —
        // it yields by design there.
        let lines = draw_text(&mut m, 110, 6);
        assert!(lines[0].starts_with('╭'), "rounded top border: {:?}", lines[0]);
        assert!(lines[0].contains("two.rs"), "header is the title: {:?}", lines[0]);
        assert!(lines[1].contains("1 ▶ | fn a() {"), "first content row: {:?}", lines[1]);
        assert!(
            !lines[1..4].iter().any(|l| l.contains("two.rs")),
            "the header is not also a content row"
        );
        assert!(lines[4].contains("←/→ fold"), "footer badges: {:?}", lines[4]);
        assert!(lines[4].contains("line 1 / 7"), "footer position: {:?}", lines[4]);
        assert!(lines[5].starts_with('╰'), "bottom border: {:?}", lines[5]);
    }

    // ------------------------------------------------
    // AI ask panel (see `crate::ai`, docs/tui/AI.md).
    // ------------------------------------------------

    /// A scripted stub chat server: one canned
    /// response per connection, in order. Returns the
    /// base URL to configure the panel with.
    fn ai_stub(responses: Vec<String>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                // Read the request: headers, then the
                // body per Content-Length.
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_at = None;
                while body_at.is_none() {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if let Some(p) =
                                buf.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                body_at = Some(p + 4);
                            }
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
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                }
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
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
            system_prompt_extra: String::new(),
            context_policy: ai::ContextPolicy::Full,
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
        m.ai.config = Some(cfg);
        m.ai.providers = vec![ai::Provider {
            name: "stub".to_string(),
            base_url: base_url.to_string(),
            model: "stub/model".to_string(),
            api_key_env: String::new(),
        }];
        m.ai.active_provider = 0;
        let (target, path) = m.ai_target();
        m.ai.target = Some(target);
        m.ai.target_path = path;
        m.ai.open = true;
    }

    /// Pump the event drain until the in-flight
    /// request (and any NEED follow-ups) settles.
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

    #[test]
    fn ai_ask_runs_the_need_fetch_loop() {
        let url = ai_stub(vec![
            ai_sse(&["NEED: lines 1-2"]),
            ai_sse(&["Fetched answer."]),
        ]);
        let mut m = two_root_model();
        open_ai(&mut m, &url);
        m.ai.input = "What does a do?".to_string();
        m.ai.input_cursor = m.ai.input.chars().count();
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.streaming(), "the send dispatched a request");
        ai_wait_idle(&mut m);
        // The fetch shows as a notice; the NEED reply
        // itself is not rendered as an answer.
        assert_eq!(
            ai_notices(&m),
            vec!["fetching lines 1–2 · +2 lines".to_string()]
        );
        assert_eq!(ai_answers(&m), vec!["Fetched answer.".to_string()]);
        // History: context question, the NEED reply,
        // the fetched chunk, the final answer.
        assert_eq!(m.ai.history.len(), 4);
        assert!(
            m.ai.history[2]
                .content
                .starts_with("[gev fetched: lines 1–2]"),
            "fetched chunk in history: {}",
            m.ai.history[2].content
        );
        assert_eq!(m.ai.history[3].content, "Fetched answer.");
    }

    #[test]
    fn ai_send_over_the_cap_warns_once_then_sends() {
        let url = ai_stub(vec![ai_sse(&["Big answer."])]);
        // A ~40k-char section: the assembled request
        // estimates well over the ~8k soft cap.
        let big = "x".repeat(40_000);
        let src = format!("fn a() {{\n    {big}\n}}\n");
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let sections = vec![Section::new("fn", "fn a() {", 1, 3)];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "big.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        let mut m = Model::new(finish(outline, lines));
        open_ai(&mut m, &url);
        // First Enter (empty input = the default
        // question) only warns: nothing is sent, no
        // question is recorded, the preview shows why.
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.cap_warned, "the cap warning is armed");
        assert!(!m.ai.streaming(), "nothing was sent");
        assert!(m.ai.entries.is_empty(), "no question recorded yet");
        let preview = m.ai_preview();
        assert!(
            preview.contains("over the ~8k soft cap"),
            "preview shows the overage: {preview}"
        );
        // Second Enter sends anyway.
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.streaming(), "the second Enter sent");
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Big answer.".to_string()]);
    }

    /// `ai_stub`, but every request body the stub
    /// receives is recorded (in order) for the
    /// observability tests to compare against the
    /// logged payload sidecars.
    fn ai_stub_recording(
        responses: Vec<String>,
    ) -> (String, Arc<std::sync::Mutex<Vec<Vec<u8>>>>) {
        use std::io::{Read, Write};
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = bodies.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_at = None;
                while body_at.is_none() {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                body_at = Some(p + 4);
                            }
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
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    seen.lock().unwrap().push(buf[at..at + len].to_vec());
                }
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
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
    fn ai_log_home(base_url: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "gev-ailog-{}-{}",
            std::process::id(),
            ailog::new_session_id()
        ));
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

    #[test]
    fn ai_logging_records_a_need_round_verbatim() {
        let usage1 = serde_json::json!({
            "prompt_tokens": 100, "completion_tokens": 5, "cost": 0.001,
            "prompt_tokens_details": {"cached_tokens": 40},
            "completion_tokens_details": {"reasoning_tokens": 3}
        });
        let usage2 = serde_json::json!({
            "prompt_tokens": 150, "completion_tokens": 10, "cost": 0.002,
            "prompt_tokens_details": {"cached_tokens": 50}
        });
        let (url, bodies) = ai_stub_recording(vec![
            ai_sse_events(&[
                r#"{"choices":[{"delta":{"reasoning":"checking"}}]}"#,
                r#"{"choices":[{"delta":{"content":"NEED: lines 1-2"}}]}"#,
                &format!(r#"{{"choices":[],"usage":{usage1}}}"#),
            ]),
            ai_sse_events(&[
                r#"{"choices":[{"delta":{"content":"Fetched answer."}}]}"#,
                &format!(r#"{{"choices":[],"usage":{usage2}}}"#),
            ]),
        ]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let (home, log_dir) = ai_log_home(&url);
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        std::env::set_var("GEV_AI_LOG_DIR", &log_dir);
        let mut m = two_root_model();
        press(&mut m, KeyCode::Char('a'));
        // The logger exists now; the env has done its
        // job (restoring early keeps a panicking test
        // from leaking it into others).
        match &old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("GEV_AI_LOG_DIR");
        assert!(m.ai.log.is_some(), "logging configured → logger created");
        assert!(
            ai_notices(&m)
                .iter()
                .any(|n| n.starts_with("research logging on → ")),
            "the open announced logging: {:?}",
            ai_notices(&m)
        );
        m.ai.input = "What does a do?".to_string();
        m.ai.input_cursor = m.ai.input.chars().count();
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Fetched answer.".to_string()]);

        let session = only_session_dir(&log_dir);
        let events = read_log_events(&session);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "session_start",
                "turn_start",
                "request_start",
                "request_end",
                "retrieval",
                "request_start",
                "request_end",
                "turn_end"
            ],
            "the NEED round is fully recorded, in order"
        );
        // session_start: effective config, no key.
        let start = &events[0];
        assert_eq!(start["provider"], "default");
        assert_eq!(start["model"], "stub/model");
        assert_eq!(start["key_present"], false);
        assert_eq!(start["file"]["language"], "rust");
        assert_eq!(start["context_policy"], "full");
        // turn_start: the original question, the target.
        assert_eq!(events[1]["question"], "What does a do?");
        assert_eq!(events[1]["target"]["kind"], "section");
        // The logged request bodies are byte-identical
        // to what the stub received.
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2, "two API requests");
        for (i, rid) in [(0, 1), (1, 2)] {
            let sidecar =
                std::fs::read(session.join(format!("payloads/t1-r{rid}-request.json"))).unwrap();
            assert_eq!(sidecar, bodies[i], "request {rid} sidecar == wire bytes");
            let ev = &events[2 + i * 3];
            assert_eq!(ev["bytes"], bodies[i].len());
            assert_eq!(ev["sha256"], ailog::sha256_hex(&bodies[i]));
        }
        // request_end: status, timings, verbatim usage.
        let end1 = &events[3];
        assert_eq!(end1["outcome"], "completed");
        assert_eq!(end1["status"], 200);
        assert!(end1["duration_ms"].is_number());
        assert!(end1["time_to_first_token_ms"].is_number());
        assert_eq!(end1["usage"], usage1, "usage recorded verbatim");
        // The NEED response sidecar: full reply +
        // reasoning + the raw NEED line.
        let resp1: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(session.join("payloads/t1-r1-response.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(resp1["content"], "NEED: lines 1-2");
        assert_eq!(resp1["reasoning"], "checking");
        assert_eq!(resp1["need"], "NEED: lines 1-2");
        // The retrieval: the sidecar is exactly the
        // text appended to the conversation.
        let ret = &events[4];
        assert_eq!(ret["need"]["kind"], "lines");
        assert_eq!(ret["need"]["argument"], "1-2");
        assert_eq!(ret["need"]["raw"], "NEED: lines 1-2");
        assert_eq!(ret["request_id"], 1);
        assert_eq!(ret["lines"], 2);
        let fetched = std::fs::read_to_string(session.join("payloads/t1-ret1-result.txt")).unwrap();
        assert_eq!(fetched, m.ai.history[2].content, "retrieval sidecar == appended text");
        // turn_end aggregates equal the sums of the
        // two requests' usage.
        let turn = &events[7];
        assert_eq!(turn["outcome"], "answered");
        assert_eq!(turn["requests"], 2);
        assert_eq!(turn["need_rounds"], 1);
        assert_eq!(turn["usage"]["input_tokens"], 250);
        assert_eq!(turn["usage"]["output_tokens"], 15);
        assert_eq!(turn["usage"]["cache_read_tokens"], 90);
        assert_eq!(turn["usage"]["reasoning_tokens"], 3);
        assert!((turn["usage"]["cost"].as_f64().unwrap() - 0.003).abs() < 1e-9);
        assert_eq!(turn["fetched_lines"], 2);
        // session_end lands when the model (and its
        // logger) is dropped.
        drop(m);
        let events = read_log_events(&session);
        let last = events.last().unwrap();
        assert_eq!(last["kind"], "session_end");
        assert_eq!(last["turns"], 1);
        assert_eq!(last["requests"], 2);
        assert_eq!(last["log_errors"], 0);
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn ai_logging_off_by_default_creates_nothing() {
        let url = ai_stub(vec![ai_sse(&["Plain answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let (home, _log_dir) = ai_log_home(&url);
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        std::env::remove_var("GEV_AI_LOG_DIR");
        let mut m = two_root_model();
        press(&mut m, KeyCode::Char('a'));
        match &old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert!(m.ai.log.is_none(), "no log config → no logger");
        assert!(
            !ai_notices(&m).iter().any(|n| n.contains("research logging")),
            "no logging notice: {:?}",
            ai_notices(&m)
        );
        m.ai.input = "What does a do?".to_string();
        m.ai.input_cursor = m.ai.input.chars().count();
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Plain answer.".to_string()]);
        // Nothing but the config directory exists in
        // the temp HOME: no session dirs anywhere.
        let names: Vec<String> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [".config".to_string()]);
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn ai_logging_records_a_cancelled_turn() {
        use std::io::{Read, Write};
        // A slow drip: one token, a long pause, then
        // the rest — cancelling mid-stream is the
        // point.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            stream.write_all(head.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n")
                .unwrap();
            stream.flush().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(3));
            let _ = stream.write_all(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"two\"}}]}\n\ndata: [DONE]\n\n",
            );
            let _ = stream.flush();
        });
        let url = format!("http://{addr}/v1");
        let _home_guard = HOME_LOCK.lock().unwrap();
        let (home, log_dir) = ai_log_home(&url);
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        std::env::set_var("GEV_AI_LOG_DIR", &log_dir);
        let mut m = two_root_model();
        press(&mut m, KeyCode::Char('a'));
        match &old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("GEV_AI_LOG_DIR");
        assert!(m.ai.log.is_some());
        m.ai.input = "Slow question?".to_string();
        m.ai.input_cursor = m.ai.input.chars().count();
        press(&mut m, KeyCode::Enter);
        // Wait for the first token to land in the
        // transcript, then cancel with Esc.
        for _ in 0..500 {
            m.poll_ai_events();
            if ai_answers(&m).iter().any(|a| a.contains("one")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(m.ai.streaming(), "the drip is still streaming");
        press(&mut m, KeyCode::Esc);
        assert!(!m.ai.streaming(), "Esc cancelled the request");
        let session = only_session_dir(&log_dir);
        let events = read_log_events(&session);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            ["session_start", "turn_start", "request_start", "request_end", "turn_end"],
            "a cancelled turn still closes its records"
        );
        assert_eq!(events[3]["outcome"], "cancelled");
        assert!(events[3]["time_to_first_token_ms"].is_number());
        assert_eq!(events[4]["outcome"], "cancelled");
        let resp: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(session.join("payloads/t1-r1-response.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(resp["partial"], true, "the partial response is marked");
        assert_eq!(resp["content"], "one", "what arrived is what is recorded");
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn ai_open_without_a_key_opens_with_the_setup_notice() {
        // A temp HOME whose ai.toml names an env var
        // that is not set: `a` opens the panel anyway —
        // the provider switcher must stay reachable —
        // with the setup notice inside it, and sending
        // is what refuses.
        let dir = std::env::temp_dir().join(format!("gev-ai-nokey-{}", std::process::id()));
        let cfg_dir = dir.join(".config").join("gev");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::write(
            cfg_dir.join("ai.toml"),
            "api_key_env = \"GEV_TEST_KEY_NEVER_SET\"\n",
        )
        .unwrap();
        let _home_guard = HOME_LOCK.lock().unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &dir);
        let mut m = two_root_model();
        press(&mut m, KeyCode::Char('a'));
        match old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert!(m.ai.open, "the panel opens");
        let notices: Vec<&str> = m
            .ai
            .entries
            .iter()
            .filter_map(|e| match e {
                AiEntry::Notice(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "one setup notice: {notices:?}");
        assert!(
            notices[0].contains("GEV_TEST_KEY_NEVER_SET"),
            "the notice names the env var: {}",
            notices[0]
        );
        assert!(
            notices[0].contains("ai.toml"),
            "the notice names the config file: {}",
            notices[0]
        );
        // Enter (a send attempt) refuses: nothing
        // streams, no history is recorded, and the
        // refusal lands as another notice.
        press(&mut m, KeyCode::Enter);
        assert!(!m.ai.streaming(), "nothing was sent");
        assert!(m.ai.history.is_empty(), "no question recorded");
        assert_eq!(
            m.ai
                .entries
                .iter()
                .filter(|e| matches!(e, AiEntry::Notice(_)))
                .count(),
            2,
            "the send refusal is a second notice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tests that point $HOME at a temp directory hold
    /// this lock for their whole body: HOME is
    /// process-global and the test threads run in
    /// parallel, so two such tests must never overlap.
    static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn stub_models() -> Vec<ai::ModelInfo> {
        vec![
            ai::ModelInfo {
                id: "vendor/alpha".to_string(),
                context_length: Some(262_144),
                free: false,
            },
            ai::ModelInfo {
                id: "vendor/free-one:free".to_string(),
                context_length: Some(128_000),
                free: true,
            },
            ai::ModelInfo {
                id: "other/beta".to_string(),
                context_length: None,
                free: false,
            },
        ]
    }

    #[test]
    fn dropdown_lists_providers_then_models_and_a_pick_persists_the_override() {
        let mut m = two_root_model();
        open_ai(&mut m, "http://127.0.0.1:9");
        m.ai.models_cache
            .push(("stub".to_string(), Ok(stub_models())));
        press_ctrl(&mut m, KeyCode::Char('p'));
        assert!(m.ai.dropdown.is_some(), "Ctrl+P opens the switcher");
        assert_eq!(
            m.dropdown_items(),
            vec![
                DropItem::Provider(0),
                DropItem::AddProvider,
                DropItem::Model(0),
                DropItem::Model(1),
                DropItem::Model(2),
            ]
        );
        // Typing filters the models (never the
        // providers) and lands on the first match.
        press(&mut m, KeyCode::Char('f'));
        press(&mut m, KeyCode::Char('r'));
        assert_eq!(
            m.dropdown_items(),
            vec![
                DropItem::Provider(0),
                DropItem::AddProvider,
                DropItem::Model(1),
            ]
        );
        // Enter picks it: the override is remembered in
        // the state slice, the effective config follows,
        // and the dropdown closes.
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.dropdown.is_none());
        assert_eq!(
            m.state_ai.model_for("stub"),
            Some("vendor/free-one:free")
        );
        assert_eq!(
            m.ai.config.as_ref().map(|c| c.model.as_str()),
            Some("vendor/free-one:free")
        );
        // Esc from a reopened dropdown just closes it.
        press_ctrl(&mut m, KeyCode::Char('p'));
        assert!(m.ai.dropdown.is_some());
        press(&mut m, KeyCode::Esc);
        assert!(m.ai.dropdown.is_none());
        assert!(m.ai.open, "the panel itself stayed open");
    }

    #[test]
    fn dropdown_after_a_failed_fetch_shows_the_error_and_the_current_model() {
        let mut m = two_root_model();
        open_ai(&mut m, "http://127.0.0.1:9");
        m.ai.models_cache.push((
            "stub".to_string(),
            Err("HTTP 500: boom".to_string()),
        ));
        press_ctrl(&mut m, KeyCode::Char('p'));
        assert_eq!(
            m.dropdown_items(),
            vec![
                DropItem::Provider(0),
                DropItem::AddProvider,
                DropItem::CurrentModel,
            ]
        );
        m.ai.last_visible = 10; // as a draw would have set it
        let text: String = m
            .ai_dropdown_lines(m.theme.ui())
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("HTTP 500: boom"), "the error shows: {text}");
        assert!(
            text.contains("stub/model (current)"),
            "the current model shows: {text}"
        );
    }

    #[test]
    fn provider_switch_persists_the_choice_and_loads_its_models() {
        let dir = std::env::temp_dir().join(format!("gev-ai-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.toml");
        let mut m = two_root_model();
        m.attach_state(
            Some(path.clone()),
            PersistedState::default(),
            false,
        );
        open_ai(&mut m, "http://127.0.0.1:9");
        m.ai.providers.push(ai::Provider {
            name: "second".to_string(),
            base_url: "http://127.0.0.1:9".to_string(),
            model: "second/model".to_string(),
            api_key_env: String::new(),
        });
        m.ai.models_cache
            .push(("second".to_string(), Ok(stub_models())));
        press_ctrl(&mut m, KeyCode::Char('p'));
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Enter);
        assert_eq!(m.ai.active_provider, 1);
        assert_eq!(
            m.ai.config.as_ref().map(|c| c.provider_name.as_str()),
            Some("second")
        );
        assert_eq!(
            m.ai.config.as_ref().map(|c| c.model.as_str()),
            Some("second/model")
        );
        assert!(m.ai.dropdown.is_some(), "the dropdown stays open");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("ai_provider = \"second\""),
            "the choice persisted: {text}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn switching_is_disabled_while_a_request_streams() {
        let mut m = two_root_model();
        open_ai(&mut m, "http://127.0.0.1:9");
        let (tx, rx) = std::sync::mpsc::channel();
        m.ai.rx = Some(rx);
        m.ai.cancel = Some(Arc::new(AtomicBool::new(false)));
        press_ctrl(&mut m, KeyCode::Char('p'));
        assert!(m.ai.dropdown.is_none(), "no dropdown mid-stream");
        let status = m.status.clone().unwrap_or_default();
        assert!(
            status.contains("disabled while a request is streaming"),
            "the status explains: {status}"
        );
        drop(tx);
        m.ai.rx = None;
        m.ai.cancel = None;
    }

    /// Drive the add-provider form: open the dropdown,
    /// choose "+ add provider…", type the four fields.
    fn form_add_provider(m: &mut Model, name: &str, base_url: &str, env: &str, model: &str) {
        press_ctrl(m, KeyCode::Char('p'));
        // The add row sits right after the providers.
        let providers = m.ai.providers.len();
        for _ in 0..providers {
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
        type_text(m, env);
        press(m, KeyCode::Tab);
        type_text(m, model);
        press(m, KeyCode::Enter);
    }

    #[test]
    fn form_add_provider_falls_back_to_state_when_ai_toml_cannot_be_appended() {
        // A temp HOME whose ai.toml ends in a foreign
        // table: appending a [[providers]] entry there
        // would land inside that table, so the provider
        // must be stored in state instead.
        let dir = std::env::temp_dir().join(format!("gev-ai-form-{}", std::process::id()));
        let cfg_dir = dir.join(".config").join("gev");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::write(cfg_dir.join("ai.toml"), "[other]\nx = 1\n").unwrap();
        let state_path = dir.join("state.toml");
        let _home_guard = HOME_LOCK.lock().unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &dir);
        let mut m = two_root_model();
        m.attach_state(
            Some(state_path.clone()),
            PersistedState::default(),
            false,
        );
        open_ai(&mut m, "http://127.0.0.1:9");
        form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "", "llama3.1");
        match old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert!(m.ai.form.is_none(), "the form closed on confirm");
        assert_eq!(m.state_ai.providers.len(), 1);
        assert_eq!(m.state_ai.providers[0].name, "Local");
        assert_eq!(
            m.ai.config.as_ref().map(|c| c.provider_name.as_str()),
            Some("Local"),
            "the new provider is active"
        );
        let text = std::fs::read_to_string(&state_path).unwrap();
        assert!(
            text.contains("[[ai_providers]]") && text.contains("\"Local\""),
            "the provider persisted to state: {text}"
        );
        // ai.toml was NOT touched.
        assert_eq!(
            std::fs::read_to_string(cfg_dir.join("ai.toml")).unwrap(),
            "[other]\nx = 1\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn form_add_provider_appends_to_a_plain_ai_toml() {
        // A temp HOME whose ai.toml is the plain v1 flat
        // shape: the new provider is appended, existing
        // bytes untouched.
        let dir = std::env::temp_dir().join(format!("gev-ai-form2-{}", std::process::id()));
        let cfg_dir = dir.join(".config").join("gev");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let original = "base_url = \"https://openrouter.ai/api/v1\"\nmodel = \"m/1\"\napi_key_env = \"K\"\n";
        std::fs::write(cfg_dir.join("ai.toml"), original).unwrap();
        let _home_guard = HOME_LOCK.lock().unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &dir);
        let mut m = two_root_model();
        open_ai(&mut m, "http://127.0.0.1:9");
        form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "", "llama3.1");
        match old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        assert!(m.state_ai.providers.is_empty(), "nothing went to state");
        let after = std::fs::read_to_string(cfg_dir.join("ai.toml")).unwrap();
        assert!(after.starts_with(original), "existing bytes untouched");
        assert!(after.contains("[[providers]]"), "the entry was appended");
        assert!(after.contains("name = \"Local\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn form_rejects_a_duplicate_name_and_an_empty_endpoint() {
        let mut m = two_root_model();
        open_ai(&mut m, "http://127.0.0.1:9");
        press_ctrl(&mut m, KeyCode::Char('p'));
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.form.is_some());
        // Name duplicates the existing "stub" provider.
        for c in "stub".chars() {
            press(&mut m, KeyCode::Char(c));
        }
        press(&mut m, KeyCode::Tab);
        for c in "http://x/v1".chars() {
            press(&mut m, KeyCode::Char(c));
        }
        press(&mut m, KeyCode::Tab);
        press(&mut m, KeyCode::Tab);
        press(&mut m, KeyCode::Enter);
        let form = m.ai.form.as_ref().expect("the form stayed open");
        assert!(
            form.error
                .as_deref()
                .is_some_and(|e| e.contains("already exists")),
            "the duplicate is refused: {:?}",
            form.error
        );
        // Esc cancels without adding anything.
        press(&mut m, KeyCode::Esc);
        assert!(m.ai.form.is_none());
        assert_eq!(m.ai.providers.len(), 1);
    }

    // ------------------------------------------------
    // Rendered-text selection (view mode + AI panel;
    // see `crate::textsel`).
    // ------------------------------------------------

    fn scroll_down(m: &mut Model, col: u16, row: u16) {
        m.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    #[test]
    fn view_click_toggles_on_release_and_a_drag_selects_instead() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        let expanded = m.expanded.clone();
        // Rows: 0 file header, 1 `fn a` header, 2 the
        // blank gap line, 3 `fn b` header (both sections
        // start collapsed in this synthetic model).
        // A press alone no longer toggles: the click
        // completes on release, so a drag can supersede
        // it. The row selection still lands on the press.
        mouse_down(&mut m, 4, 3);
        assert_eq!(m.expanded, expanded, "no toggle on press");
        assert_eq!(m.selected, 3, "the press selects the row");
        mouse_up(&mut m, 4, 3);
        assert_ne!(m.expanded, expanded, "the click toggles");
        assert!(m.selection.is_none(), "a plain click selects no text");
        // A drag across the first header selects rendered
        // text and toggles nothing.
        let expanded0 = m.expanded.clone();
        mouse_down(&mut m, 0, 1);
        mouse_drag(&mut m, 16, 1);
        mouse_up(&mut m, 16, 1);
        assert_eq!(m.expanded, expanded0, "a drag never toggles");
        let sel = m.selection.expect("the drag left a selection");
        assert_eq!(sel.region, crate::textsel::SelRegion::Outline);
        let _ = draw_text(&mut m, 80, 24);
        assert!(
            m.selection_text.contains("fn a"),
            "the copy text is the rendered row: {:?}",
            m.selection_text
        );
    }

    #[test]
    fn view_ctrl_c_copies_only_with_a_selection() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        // No selection: Ctrl+C stays the established
        // no-op — nothing reaches the clipboard path.
        press_ctrl(&mut m, KeyCode::Char('c'));
        assert!(m.take_clipboard_osc52().is_none());
        assert!(m.status.is_none());
        // With a selection it copies and says so.
        mouse_down(&mut m, 0, 1);
        mouse_drag(&mut m, 8, 1);
        mouse_up(&mut m, 8, 1);
        let _ = draw_text(&mut m, 80, 24);
        press_ctrl(&mut m, KeyCode::Char('c'));
        let status = m.status.clone().unwrap_or_default();
        assert!(status.starts_with("copied "), "status: {status}");
        assert!(status.ends_with(" chars"), "status: {status}");
        assert!(
            m.take_clipboard_osc52().is_some(),
            "the OSC 52 payload was queued"
        );
    }

    #[test]
    fn selection_clears_on_esc_scroll_and_other_keys() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        let drag = |m: &mut Model| {
            mouse_down(m, 0, 1);
            mouse_drag(m, 8, 1);
            mouse_up(m, 8, 1);
            assert!(m.selection.is_some());
        };
        // Esc clears the selection instead of quitting.
        drag(&mut m);
        let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!quit, "Esc with a selection does not quit");
        assert!(m.selection.is_none());
        // A scroll clears it too.
        drag(&mut m);
        scroll_down(&mut m, 4, 4);
        assert!(m.selection.is_none(), "scrolling clears the selection");
        // Any other key clears it as a side effect.
        drag(&mut m);
        press(&mut m, KeyCode::Down);
        assert!(m.selection.is_none(), "acting clears the selection");
    }

    #[test]
    fn panel_drag_selects_transcript_text_and_ctrl_c_copies() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        open_ai(&mut m, "http://127.0.0.1:9");
        let _ = draw_text(&mut m, 80, 24);
        let outer = m.ai.outer_rect.expect("the panel was drawn");
        // Drag across the send-preview row: it sits
        // directly under the transcript area.
        let inner = m.ai.rect.expect("the panel inner rect");
        let row = inner.y + m.ai.last_visible as u16;
        assert!(row > outer.y && row < outer.y + outer.height);
        mouse_down(&mut m, outer.x + 1, row);
        mouse_drag(&mut m, outer.x + 12, row);
        mouse_up(&mut m, outer.x + 12, row);
        let sel = m.selection.expect("the panel drag selected");
        assert_eq!(sel.region, crate::textsel::SelRegion::Panel);
        let _ = draw_text(&mut m, 80, 24);
        assert!(
            !m.selection_text.trim().is_empty(),
            "the transcript text was captured: {:?}",
            m.selection_text
        );
        press_ctrl(&mut m, KeyCode::Char('c'));
        assert!(m.take_clipboard_osc52().is_some(), "the copy was queued");
        // Esc clears the selection, not the panel.
        mouse_down(&mut m, outer.x + 1, row);
        mouse_drag(&mut m, outer.x + 12, row);
        mouse_up(&mut m, outer.x + 12, row);
        assert!(m.selection.is_some());
        press(&mut m, KeyCode::Esc);
        assert!(m.selection.is_none());
        assert!(m.ai.open, "the panel stayed open");
    }

    // ------------------------------------------------
    // Ask-on-selection: the outline text selection as
    // the AI target (see `selection_target`).
    // ------------------------------------------------

    fn mouse_right(m: &mut Model, column: u16, row: u16) {
        mouse(m, MouseEventKind::Down(MouseButton::Right), column, row);
    }

    /// Drag-select rendered rows `y0..=y1` of the
    /// outline (a two-root-style chrome-off viewport).
    fn drag_rows(m: &mut Model, y0: u16, y1: u16) {
        mouse_down(m, 1, y0);
        mouse_drag(m, 12, y1);
        mouse_up(m, 12, y1);
        assert!(m.selection.is_some(), "the drag selected");
    }

    #[test]
    fn selection_target_expands_a_folded_header_to_the_whole_section() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        // Rows: 0 file header, 1 `fn a` header (folded),
        // 2 the line-4 root row, 3 `fn b` header.
        drag_rows(&mut m, 1, 1);
        let (target, path) = m.selection_target().expect("a selection target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (1, 3));
        assert_eq!(
            target.blocks,
            vec![ai::TargetBlock {
                start_line: 1,
                end_line: 3,
                source: "fn a() {\n    x();\n}".to_string(),
            }]
        );
        // The selection IS section a: a contains it and
        // takes the outline marker.
        assert_eq!(path, Some(vec![0]));
        assert_eq!(target.container.as_deref(), Some("fn a() {"));
    }

    #[test]
    fn selection_target_body_rows_are_their_lines_with_the_section_as_container() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        // Rows now: 0 header, 1 a header, 2 body line 2,
        // 3 body line 3, 4 root line 4, 5 b header.
        drag_rows(&mut m, 2, 3);
        let (target, path) = m.selection_target().expect("a selection target");
        assert_eq!(target.blocks.len(), 1);
        assert_eq!(
            (target.blocks[0].start_line, target.blocks[0].end_line),
            (2, 3)
        );
        assert_eq!(target.blocks[0].source, "    x();\n}");
        assert_eq!(path, Some(vec![0]));
        assert_eq!(target.container.as_deref(), Some("fn a() {"));
        // The context message names the selection and
        // its container, marks a's header in the
        // outline, and fences exactly lines 2–3.
        m.ai.config = Some(ai_test_config("http://127.0.0.1:9"));
        m.ai.target = Some(target);
        m.ai.target_path = path;
        let messages = m.ai_pending_messages("What does this do?");
        let content = &messages[1].content;
        assert!(
            content.contains("Target: selection, lines 2-3 (in fn a() {)"),
            "{content}"
        );
        assert!(content.contains(">>> "), "the outline marks a: {content}");
        assert!(content.contains("```rust\n    x();\n}\n```"), "{content}");
        assert!(
            !content.contains("y();"),
            "nothing outside the selection: {content}"
        );
    }

    #[test]
    fn selection_target_merges_a_body_line_and_the_gap_line_after_it() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        // Body line 3 (row 3) and the root gap line 4
        // (row 4) are adjacent in the source: one block,
        // and no single section contains the span.
        drag_rows(&mut m, 3, 4);
        let (target, path) = m.selection_target().expect("a selection target");
        assert_eq!(target.blocks.len(), 1, "adjacent lines merge");
        assert_eq!((target.start_line, target.end_line), (3, 4));
        assert_eq!(target.blocks[0].source, "}\n");
        assert_eq!(path, None);
        assert_eq!(target.container, None);
    }

    #[test]
    fn selection_target_keeps_disjoint_ranges_as_labeled_blocks() {
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.expanded.insert(vec![1]);
        press(&mut m, KeyCode::Char('c')); // compact: the line-4 gap row vanishes
        // Rows now: 0 header, 1 a header, 2 body 2,
        // 3 body 3, 4 b header, 5 body 6, 6 body 7.
        drag_rows(&mut m, 3, 5);
        let (target, _) = m.selection_target().expect("a selection target");
        assert_eq!(
            target.blocks.len(),
            2,
            "the hidden gap splits the ranges: {:?}",
            target.blocks
        );
        assert_eq!(
            (target.blocks[0].start_line, target.blocks[0].end_line),
            (3, 3)
        );
        assert_eq!(
            (target.blocks[1].start_line, target.blocks[1].end_line),
            (5, 6)
        );
        assert_eq!(target.total_lines(), 3);
        // The context message labels each block.
        let msg = ai::context_message("two.rs", "rust", "", &target, "Why?");
        assert!(msg.contains("Lines 3–3:\n```rust\n}\n```"), "{msg}");
        assert!(
            msg.contains("Lines 5–6:\n```rust\nfn b() {\n    y();\n```"),
            "{msg}"
        );
    }

    /// Point HOME at a temp dir whose gev ai.toml names
    /// a keyless stub provider, so pressing `a` opens
    /// the panel against the stub. Restores HOME and
    /// removes the dir on drop; pair with HOME_LOCK.
    struct TempAiHome {
        dir: std::path::PathBuf,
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
            let dir = std::env::temp_dir().join(format!(
                "gev-ai-selhome-{}",
                std::process::id()
            ));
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

    #[test]
    fn a_with_a_selection_asks_about_it_and_the_snapshot_survives_clearing() {
        let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        drag_rows(&mut m, 2, 3);
        // `a` is the one key that does not clear the
        // selection first: the panel opens with the
        // selection attached, and the highlight stays.
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        assert!(m.selection.is_some(), "the marker highlight survives");
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (2, 3));
        let preview = m.ai_preview();
        assert!(
            preview.starts_with("selection · lines 2–3 · 2 lines · "),
            "{preview}"
        );
        assert!(preview.contains("stub/model"), "{preview}");
        // Clearing the selection now must not touch the
        // snapshotted target.
        m.clear_selection();
        let target = m.ai.target.as_ref().expect("still a target");
        assert_eq!((target.start_line, target.end_line), (2, 3));
        // The ask goes out with the selection as the
        // context, under the selection's default
        // question.
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains("Target: selection, lines 2-3 (in fn a() {)"),
            "{first}"
        );
        assert!(first.contains("    x();"), "{first}");
        assert!(
            first.contains("Question: Explain these lines."),
            "{first}"
        );
        assert_eq!(ai_answers(&m), vec!["Selection answer."]);
    }

    #[test]
    fn right_click_inside_a_selection_asks_outside_does_nothing() {
        let url = ai_stub(vec![]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        drag_rows(&mut m, 1, 1);
        // A right-click outside the selection: nothing.
        mouse_right(&mut m, 20, 3);
        assert!(!m.ai.open);
        // Inside the selection: the panel opens with
        // the folded section's full range attached.
        mouse_right(&mut m, 5, 1);
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (1, 3));
        // With the panel open, right-clicks are inert.
        mouse_right(&mut m, 5, 1);
        assert!(m.ai.open);
        // And with no selection at all, nothing opens.
        let mut m2 = two_root_model();
        set_viewport(&mut m2, 80, 24, 0);
        mouse_right(&mut m2, 5, 1);
        assert!(!m2.ai.open);
    }

    #[test]
    fn comments_view_selection_asks_about_the_comment_section() {
        let mut m = Model::new(loaded_for("c.py", COMMENT_RICH_PY));
        set_viewport(&mut m, 80, 24, 0);
        press(&mut m, KeyCode::Char('m'));
        // Comments rows: 0 file header, 1 the line-1
        // root row, 2 Alpha's header, 3 Beta, 4 Gamma.
        drag_rows(&mut m, 2, 2);
        let (target, path) = m.selection_target().expect("a selection target");
        assert!(target.selection);
        assert_eq!(path, Some(vec![0]));
        assert_eq!(target.container.as_deref(), Some("Alpha section"));
        // Alpha's header row expands to its whole
        // candidate range: the comment and the code
        // line under it.
        assert_eq!((target.start_line, target.end_line), (2, 3));
        assert_eq!(target.blocks[0].source, "# Alpha section\nx = 1");
    }

    // ------------------------------------------------
    // Reopening the panel against an existing
    // conversation: a selection trigger restarts the
    // conversation unless the selection is the very
    // one the conversation was started with.
    // ------------------------------------------------

    #[test]
    fn selection_reopen_with_a_different_selection_starts_fresh() {
        let url = ai_stub(vec![
            ai_sse(&["First answer."]),
            ai_sse(&["Second answer."]),
        ]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        // Rows: 0 header, 1 a header, 2 body 2, 3 body 3,
        // 4 root 4, 5 b header. Ask about lines 2–3.
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["First answer."]);
        assert_eq!(m.ai.history.len(), 2);
        // Close, select a different range (fn b's
        // folded header: lines 5–7), and reopen with
        // `a`: the old conversation must NOT come back.
        press(&mut m, KeyCode::Esc);
        assert!(!m.ai.open);
        drag_rows(&mut m, 5, 5);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (5, 7));
        assert!(m.ai.history.is_empty(), "the old history is gone");
        assert!(ai_answers(&m).is_empty(), "the old transcript is gone");
        let preview = m.ai_preview();
        assert!(
            preview.starts_with("selection · lines 5–7 · 3 lines · "),
            "{preview}"
        );
        // The fresh conversation's first send carries
        // the new selection, not the old one's context.
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(m.ai.history.len(), 2);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains("Target: selection, lines 5-7 (in fn b() {)"),
            "{first}"
        );
        assert!(!first.contains("lines 2-3"), "{first}");
        assert_eq!(ai_answers(&m), vec!["Second answer."]);
    }

    #[test]
    fn selection_reopen_with_the_same_selection_restores_the_conversation() {
        let url = ai_stub(vec![ai_sse(&["First answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(m.ai.history.len(), 2);
        // Close and re-select the SAME lines (a fresh
        // drag over the same rows): the ranges match
        // the stored target's, so the conversation
        // reopens unchanged.
        press(&mut m, KeyCode::Esc);
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        assert_eq!(m.ai.history.len(), 2, "the history is kept");
        assert_eq!(ai_answers(&m), vec!["First answer."]);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (2, 3));
    }

    #[test]
    fn plain_reopen_without_a_selection_restores_the_conversation() {
        let url = ai_stub(vec![ai_sse(&["First answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(m.ai.history.len(), 2);
        // Close, clear the selection entirely, and
        // reopen with a plain `a`: no comparison is
        // made — the conversation (and its selection
        // target) comes back exactly as it was.
        press(&mut m, KeyCode::Esc);
        m.clear_selection();
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        assert_eq!(m.ai.history.len(), 2, "the history is kept");
        assert_eq!(ai_answers(&m), vec!["First answer."]);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (2, 3));
    }

    #[test]
    fn selection_reopen_against_a_section_conversation_starts_fresh() {
        let url = ai_stub(vec![
            ai_sse(&["Section answer."]),
            ai_sse(&["Selection answer."]),
        ]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::new(&url);
        let mut m = two_root_model();
        set_viewport(&mut m, 80, 24, 0);
        // No selection: plain `a` starts a conversation
        // on the cursor's section (fn a, lines 1–3).
        press(&mut m, KeyCode::Char('a'));
        let target = m.ai.target.as_ref().expect("a target");
        assert!(!target.selection, "a section target");
        assert_eq!((target.start_line, target.end_line), (1, 3));
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Section answer."]);
        assert_eq!(m.ai.history.len(), 2);
        // Close and select fn a's folded header — the
        // SAME lines 1–3 as the section target. A
        // section target never matches a selection, so
        // even this restarts the conversation.
        press(&mut m, KeyCode::Esc);
        drag_rows(&mut m, 1, 1);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        assert!(m.ai.history.is_empty(), "the old history is gone");
        assert!(ai_answers(&m).is_empty(), "the old transcript is gone");
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection, "the new target is the selection");
        assert_eq!((target.start_line, target.end_line), (1, 3));
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(m.ai.history.len(), 2);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains("Target: selection, lines 1-3"),
            "{first}"
        );
        assert_eq!(ai_answers(&m), vec!["Selection answer."]);
    }

    // ------------------------------------------------
    // The folded context policy: the first message is
    // the current folded view, the cursor target a
    // reference only, and a selection's lines attached
    // only where the view does not already show them.
    // ------------------------------------------------

    /// Two sections with distinctive body lines (the
    /// `two_root_model` shape): alpha at 1–3, a blank
    /// root line 4, beta at 5–7.
    fn folded_model() -> Model {
        let src = "fn alpha() {\n    alpha_body();\n}\n\nfn beta() {\n    beta_body();\n}\n";
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let sections = vec![
            Section::new("fn", "fn alpha() {", 1, 3),
            Section::new("fn", "fn beta() {", 5, 7),
        ];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "fold.rs".to_string(),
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

    /// The row index of the section header at `path`.
    fn header_row(m: &Model, path: &[usize]) -> usize {
        m.rows
            .iter()
            .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if head == path))
            .expect("the section has a header row")
    }

    #[test]
    fn folded_collapsed_sections_send_headers_only() {
        let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Folded answer."])]);
        let mut m = folded_model();
        m.selected = header_row(&m, &[0]);
        open_ai_folded(&mut m, &url);
        // The preview names the policy, the view's row
        // count, and the reference-only target.
        let preview = m.ai_preview();
        assert!(
            preview.starts_with(
                "folded view · 4 rows · target: section fn alpha() { (reference only) · "
            ),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Folded answer.".to_string()]);
        let first = &m.ai.history[0].content;
        // The view text: the header row and both
        // sections' header lines — and no hidden body
        // lines anywhere.
        assert!(
            first.starts_with("File: fold.rs (rust)\n\nView:\nfold.rs\n"),
            "{first}"
        );
        // The whole view block, byte for byte: header
        // row, both section lines at outline depth, the
        // numbered blank root line.
        assert!(
            first.contains(
                "View:\nfold.rs\n    1-3  fn alpha() {\n    4  \n    5-7  fn beta() {\n\nTarget:"
            ),
            "{first}"
        );
        assert!(!first.contains("alpha_body"), "collapsed body stays out: {first}");
        assert!(!first.contains("beta_body"), "collapsed body stays out: {first}");
        // No separate outline block, no attached source.
        assert!(!first.contains("Outline:"), "{first}");
        assert!(!first.contains("```"), "{first}");
        // The cursor target is a reference: name +
        // range, source explicitly not attached.
        assert!(
            first.contains(
                "Target: fold.rs › fn alpha() { (lines 1-3) — reference only: its source is not attached"
            ),
            "{first}"
        );
        assert!(!first.contains("It is visible in the view above"), "{first}");
        // The wire body carries the same first message,
        // under the folded system prompt.
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1, "one request went out");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(body["messages"][1]["content"], first.as_str());
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("current folded view of the file"), "{system}");
        assert!(
            system.contains("Collapsed sections appear as header lines only"),
            "{system}"
        );
    }

    #[test]
    fn folded_expanded_section_shows_its_lines_in_the_view() {
        let url = ai_stub(vec![ai_sse(&["Expanded answer."])]);
        let mut m = folded_model();
        m.expanded.insert(vec![0]);
        m.rebuild();
        m.selected = header_row(&m, &[0]);
        open_ai_folded(&mut m, &url);
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        // Alpha's body lines ride along as numbered
        // view rows; beta stays collapsed and hidden.
        assert!(first.contains("    2        alpha_body();"), "{first}");
        assert!(first.contains("    3    }"), "{first}");
        assert!(!first.contains("beta_body"), "{first}");
        assert!(!first.contains("```"), "nothing is attached: {first}");
        // The target note says the section is visible
        // in the view above.
        assert!(
            first.contains(
                "Target: fold.rs › fn alpha() { (lines 1-3) — reference only: its source is not attached. It is visible in the view above"
            ),
            "{first}"
        );
    }

    #[test]
    fn folded_cursor_on_a_collapsed_section_is_reference_only() {
        let url = ai_stub(vec![ai_sse(&["Beta answer."])]);
        let mut m = folded_model();
        m.expanded.insert(vec![0]);
        m.rebuild();
        m.selected = header_row(&m, &[1]);
        open_ai_folded(&mut m, &url);
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        // Alpha is expanded: its body is in the view.
        // Beta is the collapsed cursor target: only its
        // header line is present, its body is not, and
        // nothing is attached for it.
        assert!(first.contains("alpha_body"), "{first}");
        assert!(!first.contains("beta_body"), "{first}");
        assert!(
            first.contains(
                "Target: fold.rs › fn beta() { (lines 5-7) — reference only: its source is not attached"
            ),
            "{first}"
        );
        assert!(!first.contains("It is visible in the view above"), "{first}");
        assert!(!first.contains("```"), "{first}");
    }

    #[test]
    fn folded_selection_of_visible_lines_attaches_nothing() {
        let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::folded(&url);
        let mut m = folded_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        // Rows: 0 header, 1 alpha header, 2 body 2,
        // 3 body 3, 4 root 4, 5 beta header. Select
        // alpha's two visible body rows.
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (2, 3));
        let preview = m.ai_preview();
        assert!(
            preview.contains("selection · lines 2–3 · 0 of 2 lines attached"),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: selection, lines 2-3 (in fn alpha() {) — every selected line is visible in the view above; no source is attached"
            ),
            "{first}"
        );
        assert!(!first.contains("```"), "no duplicate block: {first}");
        // Each selected line appears exactly once in
        // the whole payload: in the view, nowhere else.
        assert_eq!(first.matches("alpha_body").count(), 1, "{first}");
        assert_eq!(ai_answers(&m), vec!["Selection answer.".to_string()]);
    }

    #[test]
    fn folded_selection_of_a_folded_header_attaches_its_hidden_lines() {
        let url = ai_stub(vec![ai_sse(&["Header answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::folded(&url);
        let mut m = folded_model();
        set_viewport(&mut m, 80, 24, 0);
        // All folded. Rows: 0 header, 1 alpha header,
        // 2 the line-4 root row, 3 beta header. Select
        // beta's folded header: the selection is lines
        // 5–7, of which only the header line is in the
        // view — lines 6–7 attach.
        drag_rows(&mut m, 3, 3);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (5, 7));
        let preview = m.ai_preview();
        assert!(
            preview.contains("selection · lines 5–7 · 2 of 3 lines attached"),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: selection, lines 5-7 (in fn beta() {) — 2 of 3 selected lines are attached below; the rest are visible in the view above"
            ),
            "{first}"
        );
        assert!(
            first.contains("```rust\n    beta_body();\n}\n```"),
            "the hidden lines attach as one block: {first}"
        );
        assert_eq!(first.matches("beta_body").count(), 1, "{first}");
        assert!(!first.contains("alpha_body"), "{first}");
        assert_eq!(ai_answers(&m), vec!["Header answer.".to_string()]);
    }

    #[test]
    fn folded_file_header_cursor_targets_the_file() {
        let url = ai_stub(vec![ai_sse(&["File answer."])]);
        let mut m = folded_model();
        // The file-header row (index 0): not reachable
        // by ordinary navigation, but the target must
        // be the file itself — name + line count, no
        // source, no crash.
        m.selected = 0;
        open_ai_folded(&mut m, &url);
        let preview = m.ai_preview();
        assert!(
            preview.contains("target: file fold.rs (reference only)"),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["File answer.".to_string()]);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: fold.rs (the whole file, 7 lines) — reference only: no source is attached"
            ),
            "{first}"
        );
        assert!(!first.contains("```"), "{first}");
    }

    #[test]
    fn folded_gap_cursor_is_a_visible_reference() {
        let url = ai_stub(vec![ai_sse(&["Gap answer."])]);
        let mut m = folded_model();
        // The blank root line between the sections.
        m.selected = m
            .rows
            .iter()
            .position(|r| r.kind == (RowKind::RootLine { line_no: 4 }))
            .expect("the gap line has a row");
        open_ai_folded(&mut m, &url);
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: lines 4-4 (code outside any section) — reference only: its source is not attached. It is visible in the view above"
            ),
            "{first}"
        );
        assert!(!first.contains("```"), "{first}");
    }

    #[test]
    fn folded_comments_view_sends_the_comment_rows() {
        let url = ai_stub(vec![ai_sse(&["Comment answer."])]);
        let mut m = Model::new(loaded_for("c.py", COMMENT_RICH_PY));
        press(&mut m, KeyCode::Char('m'));
        assert_eq!(m.view, ViewKind::Comments);
        // Comments rows: 0 header, 1 the line-1 root
        // row, 2 Alpha's header, 3 Beta, 4 Gamma.
        m.selected = 2;
        open_ai_folded(&mut m, &url);
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Comment answer.".to_string()]);
        let first = &m.ai.history[0].content;
        assert!(first.contains("View:\n"), "{first}");
        assert!(first.contains("2-3  Alpha section"), "{first}");
        assert!(
            first.contains(
                "Target: c.py › Alpha section (lines 2-3) — reference only: its source is not attached"
            ),
            "{first}"
        );
        // The code line under the comment is not a row
        // of the comments view and is not attached.
        assert!(!first.contains("x = 1"), "{first}");
        assert!(!first.contains("```"), "{first}");
    }

    #[test]
    fn folded_logging_records_the_policy_in_session_start() {
        let url = ai_stub(vec![ai_sse(&["Logged answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let (home, log_dir) = ai_log_home(&url);
        // The shared logging home pins `full`; rewrite
        // its ai.toml to the folded policy (same stub,
        // same keyless shape).
        std::fs::write(
            home.join(".config").join("gev").join("ai.toml"),
            format!(
                "base_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"stub/model\"\ncontext_policy = \"folded\"\n"
            ),
        )
        .unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        std::env::set_var("GEV_AI_LOG_DIR", &log_dir);
        let mut m = folded_model();
        press(&mut m, KeyCode::Char('a'));
        match &old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("GEV_AI_LOG_DIR");
        assert!(m.ai.log.is_some(), "logging configured → logger created");
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Logged answer.".to_string()]);
        let first = &m.ai.history[0].content;
        assert!(first.contains("View:\n"), "the folded assembly went out: {first}");
        drop(m);
        let session = only_session_dir(&log_dir);
        let events = read_log_events(&session);
        assert_eq!(events[0]["kind"], "session_start");
        assert_eq!(events[0]["context_policy"], "folded");
        std::fs::remove_dir_all(&home).ok();
    }

    // ------------------------------------------------
    // The view context policy: the folded view and
    // the question, with no cursor target at all. Only
    // an explicit selection adds a target.
    // ------------------------------------------------

    #[test]
    fn view_no_selection_sends_view_and_question_only() {
        let (url, bodies) = ai_stub_recording(vec![ai_sse(&["View answer."])]);
        let mut m = folded_model();
        m.selected = header_row(&m, &[0]);
        open_ai_view(&mut m, &url);
        // The preview names the view and the send — no
        // target segment, whatever the cursor is on.
        let preview = m.ai_preview();
        assert!(
            preview.starts_with("folded view · 4 rows · ~"),
            "{preview}"
        );
        assert!(!preview.contains("target"), "{preview}");
        assert!(preview.contains("→ stub/model @ "), "{preview}");
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["View answer.".to_string()]);
        // The whole first message, byte for byte: the
        // view block and the document-level default
        // question — no Target line, no fence.
        let first = &m.ai.history[0].content;
        assert_eq!(
            first.as_str(),
            "File: fold.rs (rust)\n\nView:\nfold.rs\n    1-3  fn alpha() {\n    4  \n    5-7  fn beta() {\n\nQuestion: Explain this file."
        );
        assert!(!first.contains("alpha_body"), "collapsed body stays out: {first}");
        assert!(!first.contains("beta_body"), "collapsed body stays out: {first}");
        // The wire body carries the same message, under
        // the view system prompt.
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1, "one request went out");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(body["messages"][1]["content"], first.as_str());
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("current folded view of the whole file"), "{system}");
        assert!(system.contains("No target is marked"), "{system}");
    }

    #[test]
    fn view_cursor_position_does_not_change_the_payload() {
        // The crisp property of the policy: with no
        // selection, the cursor — parked on either
        // section, or clicked onto a body row — has
        // zero influence on what goes out. Three asks
        // of the same question over the same folded
        // state must produce byte-identical bodies.
        let (url, bodies) = ai_stub_recording(vec![
            ai_sse(&["One."]),
            ai_sse(&["Two."]),
            ai_sse(&["Three."]),
        ]);
        let ask = |m: &mut Model| {
            open_ai_view(m, &url);
            m.ai.input = "What does this do?".to_string();
            m.ai.input_cursor = m.ai.input.chars().count();
            press(m, KeyCode::Enter);
            ai_wait_idle(m);
            m.ai.history[0].content.clone()
        };
        // Cursor on alpha's header.
        let mut m1 = folded_model();
        m1.expanded.insert(vec![0]);
        m1.rebuild();
        m1.selected = header_row(&m1, &[0]);
        let first1 = ask(&mut m1);
        // Cursor on beta's header — a different section
        // target under any cursor-based policy.
        let mut m2 = folded_model();
        m2.expanded.insert(vec![0]);
        m2.rebuild();
        m2.selected = header_row(&m2, &[1]);
        let first2 = ask(&mut m2);
        // Cursor moved by a click onto one of alpha's
        // body rows (a click there moves the cursor
        // only — no fold toggle, no view change).
        let mut m3 = folded_model();
        m3.expanded.insert(vec![0]);
        m3.rebuild();
        set_viewport(&mut m3, 80, 24, 0);
        let expanded_before = m3.expanded.clone();
        mouse_down(&mut m3, 4, 2);
        mouse_up(&mut m3, 4, 2);
        assert_eq!(m3.expanded, expanded_before, "the click changed no fold");
        assert!(
            matches!(&m3.rows[m3.selected].kind, RowKind::Body { line_no: 2, .. }),
            "the click parked the cursor on alpha's body row: {:?}",
            m3.rows[m3.selected].kind
        );
        let first3 = ask(&mut m3);
        // Identical first messages…
        assert_eq!(first1, first2);
        assert_eq!(first1, first3);
        assert!(first1.contains("View:\n"), "{first1}");
        assert!(first1.contains("    2        alpha_body();"), "{first1}");
        assert!(!first1.contains("Target:"), "no target line at all: {first1}");
        assert!(!first1.contains("beta_body"), "{first1}");
        // …and identical bytes on the wire.
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3, "three requests went out");
        assert_eq!(bodies[0], bodies[1], "cursor on alpha vs beta");
        assert_eq!(bodies[0], bodies[2], "cursor parked vs clicked");
    }

    #[test]
    fn view_expanded_section_shows_its_lines_in_the_view() {
        let url = ai_stub(vec![ai_sse(&["Expanded answer."])]);
        let mut m = folded_model();
        m.expanded.insert(vec![0]);
        m.rebuild();
        m.selected = header_row(&m, &[1]);
        open_ai_view(&mut m, &url);
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        // Alpha's body lines ride along as numbered
        // view rows; beta stays collapsed and hidden;
        // and there is no target line of any kind.
        assert!(first.contains("    2        alpha_body();"), "{first}");
        assert!(first.contains("    3    }"), "{first}");
        assert!(!first.contains("beta_body"), "{first}");
        assert!(!first.contains("Target:"), "{first}");
        assert!(!first.contains("```"), "nothing is attached: {first}");
    }

    #[test]
    fn view_selection_of_visible_lines_attaches_nothing() {
        let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::view(&url);
        let mut m = folded_model();
        set_viewport(&mut m, 80, 24, 0);
        m.expanded.insert(vec![0]);
        m.rebuild();
        // Select alpha's two visible body rows: the
        // selection segment of the preview is the
        // folded policy's, and nothing attaches.
        drag_rows(&mut m, 2, 3);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        let preview = m.ai_preview();
        assert!(
            preview.contains("selection · lines 2–3 · 0 of 2 lines attached"),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: selection, lines 2-3 (in fn alpha() {) — every selected line is visible in the view above; no source is attached"
            ),
            "{first}"
        );
        assert!(!first.contains("```"), "no duplicate block: {first}");
        assert_eq!(first.matches("alpha_body").count(), 1, "{first}");
        assert!(first.contains("Question: Explain these lines."), "{first}");
    }

    #[test]
    fn view_selection_of_a_folded_header_attaches_its_hidden_lines() {
        let url = ai_stub(vec![ai_sse(&["Header answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let _home = TempAiHome::view(&url);
        let mut m = folded_model();
        set_viewport(&mut m, 80, 24, 0);
        // All folded; select beta's folded header (row
        // 3): lines 5–7, of which only the header line
        // is in the view — lines 6–7 attach, exactly as
        // under the folded policy.
        drag_rows(&mut m, 3, 3);
        press(&mut m, KeyCode::Char('a'));
        assert!(m.ai.open);
        let target = m.ai.target.as_ref().expect("a target");
        assert!(target.selection);
        assert_eq!((target.start_line, target.end_line), (5, 7));
        let preview = m.ai_preview();
        assert!(
            preview.contains("selection · lines 5–7 · 2 of 3 lines attached"),
            "{preview}"
        );
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        let first = &m.ai.history[0].content;
        assert!(
            first.contains(
                "Target: selection, lines 5-7 (in fn beta() {) — 2 of 3 selected lines are attached below; the rest are visible in the view above"
            ),
            "{first}"
        );
        assert!(first.contains("```rust\n    beta_body();\n}\n```"), "{first}");
        assert_eq!(first.matches("beta_body").count(), 1, "{first}");
        assert!(!first.contains("alpha_body"), "{first}");
    }

    #[test]
    fn view_logging_records_a_document_target() {
        let url = ai_stub(vec![ai_sse(&["Logged answer."])]);
        let _home_guard = HOME_LOCK.lock().unwrap();
        let (home, log_dir) = ai_log_home(&url);
        // The shared logging home pins `full`; rewrite
        // its ai.toml to the view policy.
        std::fs::write(
            home.join(".config").join("gev").join("ai.toml"),
            format!(
                "base_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"stub/model\"\ncontext_policy = \"view\"\n"
            ),
        )
        .unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        std::env::set_var("GEV_AI_LOG_DIR", &log_dir);
        let mut m = folded_model();
        // Park the cursor on beta: the log must still
        // record a document ask — no ranges, no
        // breadcrumb.
        m.selected = header_row(&m, &[1]);
        press(&mut m, KeyCode::Char('a'));
        match &old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("GEV_AI_LOG_DIR");
        assert!(m.ai.log.is_some(), "logging configured → logger created");
        press(&mut m, KeyCode::Enter);
        ai_wait_idle(&mut m);
        assert_eq!(ai_answers(&m), vec!["Logged answer.".to_string()]);
        drop(m);
        let session = only_session_dir(&log_dir);
        let events = read_log_events(&session);
        assert_eq!(events[0]["kind"], "session_start");
        assert_eq!(events[0]["context_policy"], "view");
        let turn = events
            .iter()
            .find(|e| e["kind"] == "turn_start")
            .expect("a turn_start event");
        assert_eq!(turn["target"]["kind"], "document");
        assert_eq!(turn["target"]["ranges"], serde_json::json!([]));
        assert_eq!(turn["target"]["breadcrumb"], "");
        std::fs::remove_dir_all(&home).ok();
    }

    // ------------------------------------------------
    // Find (see `crate::find`).
    // ------------------------------------------------

    const FIND_SRC: &str = "fn alpha() {\n    needle_one();\n    if true {\n        needle_two();\n    }\n}\n\nfn beta() {\n    needle_three();\n    NeedleCase();\n}\n";

    /// Type a query into the open bar, key by key.
    fn bar_type(m: &mut Model, query: &str) {
        for c in query.chars() {
            press(m, KeyCode::Char(c));
        }
    }

    #[test]
    fn find_bar_opens_types_and_lands_on_the_first_match() {
        let (mut m, path) = temp_model("findopen", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        assert!(m.search.bar_open, "the bar opens on /");
        bar_type(&mut m, "needle");
        // Smart-case: the all-lowercase query also matches
        // `NeedleCase` — four matches, in source order.
        assert_eq!(m.search.matches.len(), 4);
        assert_eq!(m.search.current, Some(0));
        assert_eq!(m.search.counter(false), "1/4");
        // The first match (line 2) is landed on: alpha was
        // expanded and the selection is its body row.
        assert!(m.expanded.contains(&vec![0]), "alpha expanded");
        let row = &m.rows[m.selected];
        assert!(
            matches!(&row.kind, RowKind::Body { line_no: 2, .. }),
            "landed on line 2: {:?}",
            row.kind
        );
        // The landed row carries the current-match span.
        assert!(
            row.search.iter().any(|&(_, _, current)| current),
            "current span on the row: {:?}",
            row.search
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_smart_case_uppercase_query_is_case_sensitive() {
        let (mut m, path) = temp_model("findcase", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "Needle");
        // Only `NeedleCase();` (line 10) matches exactly.
        assert_eq!(m.search.matches.len(), 1);
        assert_eq!(m.search.matches[0].line, 9);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_esc_keeps_the_search_and_n_and_n_cycle_with_wrap() {
        let (mut m, path) = temp_model("findcycle", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "needle");
        press(&mut m, KeyCode::Esc);
        assert!(!m.search.bar_open, "Esc closes the bar");
        assert_eq!(m.search.matches.len(), 4, "the search survives Esc");
        assert_eq!(m.status.as_deref(), Some("find: 1/4"));
        press(&mut m, KeyCode::Char('n'));
        assert_eq!(m.search.current, Some(1));
        assert_eq!(m.status.as_deref(), Some("find: 2/4"));
        assert!(
            matches!(&m.rows[m.selected].kind, RowKind::Body { line_no: 4, .. }),
            "second match is line 4"
        );
        press(&mut m, KeyCode::Char('n'));
        press(&mut m, KeyCode::Char('n'));
        assert_eq!(m.search.current, Some(3), "fourth match");
        press(&mut m, KeyCode::Char('n'));
        assert_eq!(m.search.current, Some(0), "n wraps to the first");
        press(&mut m, KeyCode::Char('N'));
        assert_eq!(m.search.current, Some(3), "N wraps back to the last");
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_jump_expands_ancestors_and_the_containing_section() {
        let (mut m, path) = temp_model("findexpand", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "needle_two");
        assert_eq!(m.search.matches.len(), 1);
        // Line 4 lives in the `if` inside `alpha`: both
        // are expanded, and the selection is the body row.
        assert!(m.expanded.contains(&vec![0]), "alpha expanded: {:?}", m.expanded);
        assert!(
            m.expanded.iter().any(|p| p.len() == 2),
            "the if section expanded too: {:?}",
            m.expanded
        );
        assert!(
            matches!(&m.rows[m.selected].kind, RowKind::Body { line_no: 4, .. }),
            "landed on line 4: {:?}",
            m.rows[m.selected].kind
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_folded_sections_tally_their_hidden_matches() {
        let (mut m, path) = temp_model("findtally", FIND_SRC);
        // A live search, nothing expanded, no jump: the
        // collapsed sections tally their hidden matches.
        m.search.query = "needle".to_string();
        m.recompute_view_matches((0, 0));
        m.rebuild();
        let header_of = |m: &Model, head: &[usize]| {
            m.rows
                .iter()
                .find(|r| matches!(&r.kind, RowKind::Section { head: h, .. } if h.as_slice() == head))
                .map(|r| r.text.clone())
                .expect("section row exists")
        };
        assert!(
            header_of(&m, &[0]).contains("·2"),
            "alpha hides the matches on lines 2 and 4: {:?}",
            header_of(&m, &[0])
        );
        assert!(
            header_of(&m, &[1]).contains("·2"),
            "beta hides lines 9 and 10: {:?}",
            header_of(&m, &[1])
        );
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_compact_reveal_lands_a_root_gap_match_visibly() {
        // A hand-built model whose line 4 is a root gap
        // line carrying the needle.
        let src = "fn a() {\n    x();\n}\n// needle at root\nfn b() {\n    y();\n}\n";
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let sections = vec![
            Section::new("fn", "fn a() {", 1, 3),
            Section::new("fn", "fn b() {", 5, 7),
        ];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "gap.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        let mut m = Model::new(finish(outline, lines));
        m.compact = true;
        m.rebuild();
        assert!(
            !m.rows
                .iter()
                .any(|r| r.kind == (RowKind::RootLine { line_no: 4 })),
            "compact hides the gap line before the search"
        );
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "needle");
        assert_eq!(m.search.matches.len(), 1);
        // The reveal exception: the gap line renders
        // despite compact, and the selection lands on it.
        let row = &m.rows[m.selected];
        assert_eq!(row.kind, RowKind::RootLine { line_no: 4 });
        assert!(
            row.search.iter().any(|&(_, _, current)| current),
            "the revealed row carries the current span"
        );
    }

    #[test]
    fn find_no_matches_counter_and_status() {
        let (mut m, path) = temp_model("findnone", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "zzz");
        assert!(m.search.matches.is_empty());
        assert_eq!(m.search.counter(false), "no matches");
        press(&mut m, KeyCode::Esc);
        assert_eq!(m.status.as_deref(), Some("find: no matches"));
        press(&mut m, KeyCode::Char('n'));
        assert_eq!(m.status.as_deref(), Some("find: no matches"));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_clear_button_semantics_close_find_bar_clear() {
        let (mut m, path) = temp_model("findclear", FIND_SRC);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "needle");
        assert_eq!(m.search.matches.len(), 4);
        // The ✕ path (close_find_bar with clear): the
        // search is gone entirely — no query, no matches,
        // no overlay spans on any row.
        m.close_find_bar(true);
        assert!(!m.search.bar_open);
        assert!(m.search.query.is_empty());
        assert!(m.search.matches.is_empty());
        assert!(m.rows.iter().all(|r| r.search.is_empty()));
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_bar_buttons_have_hit_regions() {
        let (mut m, path) = temp_model("findhits", FIND_SRC);
        set_viewport_framed(&mut m, 80, 24, 0);
        press(&mut m, KeyCode::Char('/'));
        bar_type(&mut m, "needle");
        let layout = m.bar_layout(78);
        assert_eq!(layout.hits.len(), 3, "three buttons");
        // Every hit range's midpoint maps back to its
        // button through the terminal geometry.
        for (button, start, end) in &layout.hits {
            let col = (start + end - 1) / 2;
            let got = m.bar_button_at(1 + col as u16, 1);
            assert_eq!(got, Some(*button), "button at bar col {col}");
        }
        // The content rows below are not buttons.
        assert_eq!(m.bar_button_at(10, 5), None);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_in_edit_mode_searches_only_the_section_and_selects() {
        let (mut m, path) = temp_model("findedit", FIND_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert!(m.edit.is_some(), "editing alpha");
        press_ctrl(&mut m, KeyCode::Char('f'));
        assert!(m.search.bar_open, "Ctrl+F opens the bar in edit mode");
        bar_type(&mut m, "needle");
        // The buffer is alpha only: beta's two matches are
        // out of scope.
        assert_eq!(m.search.edit_matches.len(), 2);
        assert_eq!(m.search.edit_current, Some(0));
        assert_eq!(m.search.counter(true), "1/2");
        // The match is selected: the cursor sits at its
        // end, the selection spans exactly `needle`.
        let edit = m.edit.as_ref().expect("still editing");
        assert_eq!(
            (edit.cursor_line, edit.cursor_col),
            (1, 10),
            "cursor at the match end"
        );
        assert_eq!(edit.selection_range(), Some(((1, 4), (1, 10))));
        // ↓ cycles within the section; Esc then leaves the
        // cursor on the current match, still editing.
        press(&mut m, KeyCode::Down);
        assert_eq!(m.search.edit_current, Some(1));
        press(&mut m, KeyCode::Esc);
        assert!(!m.search.bar_open);
        let edit = m.edit.as_ref().expect("Esc in the bar stays in edit mode");
        assert_eq!(
            (edit.cursor_line, edit.cursor_col),
            (3, 14),
            "cursor left on the second match"
        );
        // Typing replaces the selected match.
        press(&mut m, KeyCode::Char('z'));
        let edit = m.edit.as_ref().expect("still editing");
        assert_eq!(edit.lines[3].text, "        z_two();");
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }

    #[test]
    fn find_slash_types_text_in_edit_mode() {
        let (mut m, path) = temp_model("findslash", FIND_SRC);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        press(&mut m, KeyCode::Char('/'));
        assert!(!m.search.bar_open, "/ never opens the bar in edit mode");
        let edit = m.edit.as_ref().expect("still editing");
        assert!(edit.lines[0].text.contains('/'), "/ was typed: {:?}", edit.lines[0].text);
        std::fs::remove_file(&path).expect("temp file is cleaned up");
    }
}

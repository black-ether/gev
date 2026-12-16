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

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use rrg::model::FileOutline;

use rrg::tier2::LazyProfiles;

use crate::clipboard;
use crate::comments::CommentsData;
use crate::edit::{BufLine, EditState, LiveHighlights, SpanProvider, EDIT_HINT};
use crate::find::SearchState;
use crate::highlight::{self, FileHighlights};
use crate::keybindings;
use crate::model::{self, EditRows, Node, Path, Row, RowKind};
use crate::outline;
use crate::rawfile::{default_new_file_ending, Ending, RawFile, RawLine};
use crate::theme::{BorderStyle, LoadedTheme, PresetId, Theme, ThemeSet};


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
    /// reconciliation basis for the viewer triple —
    /// per field, the value this process last
    /// reconciled (A7f.1; see `state_ops` in
    /// `app::prefs`), *not* a snapshot of the file's
    /// current contents — so a write happens only
    /// when the effective triple actually moves
    /// against it. `main` attaches both for
    /// interactive runs only — `--dump` runs and
    /// tests never attach, so they neither read nor
    /// write state. The watcher above is unaffected:
    /// it keys on the theme file alone, never this
    /// one.
    state_path: Option<PathBuf>,
    state_known: Option<(PresetId, bool, bool)>,
    /// The AI slice of the persisted state: the panel's
    /// remembered provider/model choices, in the same
    /// write-through discipline as the triple above (a
    /// write happens when either moves). Names only —
    /// never a key. `state_ai_known` is its per-field
    /// reconciliation basis (A7f.1), not a disk
    /// snapshot: see `state_ops` in `app::prefs`.
    state_ai: gev_ai::aistate::AiSlice,
    state_ai_known: Option<gev_ai::aistate::AiSlice>,
    /// The pending-write bookkeeping for the state
    /// transactions (A6c-2): how many poll-driven
    /// retries the outstanding preference diff has
    /// had, and whether retries have stopped (a
    /// permanent failure, or the budget spent) until
    /// the next explicit change. The pending set
    /// itself is not stored — it is the diff between
    /// the effective state and the known pair above,
    /// recomputed whenever a write is attempted.
    state_pending_attempts: u32,
    state_pending_stuck: bool,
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
    pub ai: ai_panel::AiPanel,
    /// The full-viewport keyboard shortcut grid overlay
    /// (C3.3B), when open. Modal: owns keys/mouse while
    /// present; removing it restores the view underneath.
    pub(super) shortcut_grid: Option<shortcut_grid::ShortcutOverlay>,
    /// Effective keybindings (built-in defaults plus validated user
    /// overrides, C3.3C). Dispatch and the shortcut grid both read
    /// this one keymap.
    pub(super) keybindings: keybindings::Keymap,
    /// Problems found in stored keybinding overrides at startup
    /// (malformed/unsupported/conflicting entries are skipped, kept
    /// raw on disk and reported visibly in the grid).
    pub(super) keybinding_issues: Vec<String>,
    /// The rendered-text selection (see
    /// `crate::textsel`): a mouse drag in view mode or
    /// in the AI panel, copied with Ctrl+C. Never set
    /// in edit mode (the buffer has its own selection).
    pub selection: Option<crate::textsel::TextSelection>,
    /// Explicit outline selection, independent of the focused row.
    view_selection: Option<mouse::ViewSelection>,
    /// The selection's text, re-extracted from the
    /// frame buffer at every draw while a selection
    /// exists — the buffer is the ground truth of what
    /// is on screen, so the copy can never drift from
    /// the highlight.
    selection_text: String,
    /// An in-progress left-press whose click is
    /// deferred to the release (see `PendingPress`).
    press: Option<mouse::PendingPress>,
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
    /// Repository metadata for the opened document (L4.3c.1).
    /// Applied from a bounded background collection; `None`
    /// means unavailable (outside a repository, Git missing,
    /// or not collected yet). Kept separate from the
    /// conversation title and native session identity.
    pub(crate) repo: Option<crate::repo::RepositoryMetadata>,
    /// Repository-bar Show/Hide preference (persisted as
    /// `repo_bar`; default shown when metadata exists).
    pub(crate) repo_bar_enabled: bool,
    /// Per-field reconciliation basis for `repo_bar`, like the
    /// viewer triple's known state: set at attach and after a
    /// committed `SetRepoBar` op.
    pub(crate) repo_bar_known: Option<bool>,
    /// AI panel chrome-bar Show/Hide preference (persisted as
    /// `chrome_bar`; default shown).
    pub(crate) chrome_bar_enabled: bool,
    /// Per-field reconciliation basis for `chrome_bar`.
    pub(crate) chrome_bar_known: Option<bool>,
    /// A repository refresh is requested (open / save /
    /// reload / external tick) and runs on the next poll.
    repo_dirty: bool,
    /// A repository collection worker is in flight.
    repo_inflight: bool,
    /// Monotonic collection generation for discarding stale
    /// worker results.
    repo_generation: u64,
    /// Channel receiving the in-flight worker's result.
    repo_rx: Option<std::sync::mpsc::Receiver<(u64, Option<crate::repo::RepositoryMetadata>)>>,
    /// Last time a collection was started/finished (throttles
    /// external-change polling).
    pub(crate) repo_last_refresh: Option<Instant>,
    /// Last outline click (time, row, fold gutter).
    last_click: Option<(Instant, usize, bool)>,
    /// Last edit-mode press (time, logical line).
    last_edit_click: Option<(Instant, usize)>,
    /// The in-progress edit-mode drag, if any (item 3).
    /// Set by a press inside the edit block, followed by
    /// Drag events, cleared by the button's release — and
    /// by anything that ends or refreshes the edit session
    /// (exit, reload, save), so a stale drag can never act
    /// on a buffer it did not start in.
    edit_drag: Option<mouse::EditDrag>,
}

/// Construct the live highlight provider for an edit
/// session — except for fallback languages (PowerShell /
/// Julia / HCL), which stay on the Static span provider:
/// the syntect pass is far too heavy to re-run per edit
/// pause (~250 ms over a 3,000-line file vs the live path's
/// 125 ms debounce), so their buffers render the at-open
/// spans for the whole session. This is a deliberate v1
/// decision, recorded in `docs/archive/early-development/STEP-0-PLAN.md`.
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
    ("undo", "Ctrl+Z", "undo"),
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
            state_ai: gev_ai::aistate::AiSlice::default(),
            state_ai_known: None,
            state_pending_attempts: 0,
            state_pending_stuck: false,
            view: ViewKind::Structure,
            comments: None,
            parked_expanded: HashSet::new(),
            comments_force: false,
            edit: None,
            clipboard_payload: None,
            live: None,
            status: None,
            search: SearchState::default(),
            ai: ai_panel::AiPanel::default(),
            shortcut_grid: None,
            keybindings: keybindings::Keymap::default(),
            keybinding_issues: Vec::new(),
            selection: None,
            view_selection: None,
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
            repo: None,
            repo_bar_enabled: true,
            repo_bar_known: None,
            chrome_bar_enabled: true,
            chrome_bar_known: None,
            repo_dirty: true,
            repo_inflight: false,
            repo_generation: 0,
            repo_rx: None,
            repo_last_refresh: None,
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
        // The shortcut grid is full-viewport: while it is open the
        // editor claims its full allowed viewport height.
        if self.shortcut_grid.is_some() {
            return self.cap();
        }
        let content_rows = self
            .rows
            .len()
            .saturating_sub(if self.framed() { 1 } else { 0 });
        let total = content_rows
            + if self.framed() { 2 } else { 0 }
            + if self.has_footer_row() { 1 } else { 0 }
            + if self.search.bar_open { 1 } else { 0 }
            + if self.repo_bar_shown() { 1 } else { 0 }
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
        // Whole-file buffers render directly under the header.
        if self.edit.as_ref().is_some_and(|edit| edit.path.is_empty()) {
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
                        None => SpanProvider::new(
                            self.highlights.as_ref(),
                            edit.start_line,
                            edit.orig_line_count(),
                        ),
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
        // A repository collection worker is in flight: wake
        // promptly to pick up its result without blocking.
        if self.repo_inflight {
            return Duration::from_millis(20);
        }
        match self.rehighlight_wait() {
            Some(wait) => wait.min(THEME_POLL_TICK),
            None => THEME_POLL_TICK,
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
            let key = self
                .keybindings
                .primary_display(keybindings::ActionId::ViewToggleComments)
                .unwrap_or_else(|| "m".to_string());
            self.status = Some(format!(
                "comments: only {count} {noun} ({percent}% of lines) — not much to show · press {key} again to show anyway"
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
        // The whole paste is ONE undo unit, however many
        // insert/split calls it decomposes into (the undo
        // checkpoint's grouping; see `EditState::record`).
        if let Some(edit) = &mut self.edit {
            edit.begin_undo_group();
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
        if let Some(edit) = &mut self.edit {
            edit.end_undo_group();
        }
        if self.edit.is_some() {
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        // The shortcut grid owns all keys while open: nothing
        // leaks into the document, editor, search or AI panel.
        if self.shortcut_grid.is_some() {
            self.handle_shortcut_grid_key(key);
            return false;
        }
        let plain_view =
            self.edit.is_none() && !self.ai.open && !self.search.bar_open;
        let resolved = self
            .keybindings
            .resolve_key_event(keybindings::Context::CodeView, key);
        // Any key other than the effective comments-toggle key
        // disarms an armed comments force press (see
        // `toggle_comments`): the "press again" offer only
        // survives until the next non-matching keypress. The
        // predicate follows the resolved action, so rebinding the
        // toggle keeps the force-offer semantics intact.
        if !(plain_view
            && resolved == Some(keybindings::ActionId::ViewToggleComments))
        {
            self.comments_force = false;
        }
        // `?` opens the shortcut grid from the plain view (before
        // the selection-clear layer, so an existing selection
        // survives the open). Text inputs keep owning `?` because
        // this branch requires the plain view.
        if shortcut_grid::is_open_key(key) && plain_view {
            self.open_shortcut_grid();
            return false;
        }
        if self.edit.is_none() && !self.ai.open && !self.search.bar_open {
            self.last_click = None;
            match resolved {
                Some(keybindings::ActionId::ViewSelectAllRows) => {
                    self.clear_selection();
                    self.view_selection = Some(mouse::ViewSelection::All);
                    return false;
                }
                Some(keybindings::ActionId::ViewExtendSelectionUp)
                | Some(keybindings::ActionId::ViewExtendSelectionDown) => {
                    let anchor = self.view_selection_anchor();
                    self.extend_view_selection(
                        resolved == Some(keybindings::ActionId::ViewExtendSelectionDown),
                    );
                    self.select_view_rows(anchor, self.selected);
                    return false;
                }
                Some(keybindings::ActionId::ViewDeleteSelectedRows)
                    if self.view_selection.is_some() =>
                {
                    if let Some((start, end)) = self.view_selection_range() {
                        self.delete_view_lines(start, end);
                    }
                    return false;
                }
                _ => {}
            }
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
        if self.edit.is_none()
            && (self.selection.is_some() || self.view_selection.is_some())
        {
            let outline_sel = self.view_selection.is_some()
                || matches!(
                    self.selection,
                    Some(s) if s.region == crate::textsel::SelRegion::Outline
                );
            let ask_trigger = resolved == Some(keybindings::ActionId::ViewOpenAsk)
                && !self.ai.open
                && outline_sel;
            let sent_marker = self.ai.open && outline_sel;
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
        if self.edit.is_none() {
            match resolved {
                Some(keybindings::ActionId::ViewScrollPageUp) => {
                    let page = self.content_height() as isize;
                    self.scroll_by(-page);
                    return false;
                }
                Some(keybindings::ActionId::ViewScrollPageDown) => {
                    let page = self.content_height() as isize;
                    self.scroll_by(page);
                    return false;
                }
                _ => {}
            }
        }
        // The AI panel owns the keys while it is open
        // (it only opens in view mode).
        if self.ai.open {
            return self.handle_ai_key(key);
        }
        if self.edit.is_some() {
            return self.handle_edit_key(key);
        }
        // Ctrl+C no longer quits and is deliberately a
        // no-op in view mode: copying a section from view
        // mode is not part of item 4. This fixed guard
        // must precede plain `c` (compact toggle); the
        // registry records the same exclusion on the
        // ToggleCompact binding.
        if matches!(key.code, KeyCode::Char('c' | 'C'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            return false;
        }
        match resolved {
            // Esc backs out of the viewer, exactly like q
            // (item 4); the final frame stays in scrollback.
            Some(keybindings::ActionId::ViewQuit) => return true,
            Some(keybindings::ActionId::ViewMoveUp) => self.move_selection(-1),
            Some(keybindings::ActionId::ViewMoveDown) => self.move_selection(1),
            Some(keybindings::ActionId::ViewPageUp) => self.page(-1),
            Some(keybindings::ActionId::ViewPageDown) => self.page(1),
            Some(keybindings::ActionId::ViewSelectFirst) => self.select_first(),
            Some(keybindings::ActionId::ViewSelectLast) => self.select_last(),
            Some(keybindings::ActionId::ViewCollapse) => self.collapse_selected(),
            Some(keybindings::ActionId::ViewExpand) => self.expand_deeper(),
            Some(keybindings::ActionId::ViewEnterEdit) => self.enter_edit(),
            Some(keybindings::ActionId::ViewToggleCompact) => self.toggle_compact(),
            Some(keybindings::ActionId::ViewToggleComments) => self.toggle_comments(),
            Some(keybindings::ActionId::ViewCycleTheme) => self.cycle_theme(),
            Some(keybindings::ActionId::ViewOpenAsk) => self.open_ai_panel(),
            Some(keybindings::ActionId::ViewOpenFind) => self.open_find_bar(),
            Some(keybindings::ActionId::ViewNextMatch) => self.cycle_match(1),
            Some(keybindings::ActionId::ViewPreviousMatch) => self.cycle_match(-1),
            Some(keybindings::ActionId::ViewToggleChromeBar) => self.toggle_chrome_bar(),
            Some(keybindings::ActionId::ViewToggleGitBar) => self.toggle_repo_bar(),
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
        let available = (self.area.height as usize)
            .saturating_sub(if self.framed() { 2 } else { 0 })
            .saturating_sub(if self.has_footer_row() { 1 } else { 0 })
            .saturating_sub(if self.search.bar_open { 1 } else { 0 })
            .saturating_sub(if self.repo_bar_shown() { 1 } else { 0 });
        (available - self.visible_panel_rows(available)).max(1)
    }

    fn visible_panel_rows(&self, available: usize) -> usize {
        if self.ai.open && available > 2 {
            self.panel_rows().min(available - 1)
        } else {
            0
        }
    }

    /// The AI panel's height in rows: ~40% of the
    /// terminal height, floored so the transcript,
    /// preview and input always fit, and capped so a
    /// tall terminal does not give the panel the run of
    /// the frame. One definition shared by
    /// `desired_height`, `content_height` and the draw,
    /// so they cannot drift.
    fn panel_rows(&self) -> usize {
        self.panel_content_rows() + usize::from(self.ai_chrome_shown())
    }

    /// The AI panel's content height without its chrome bar: the
    /// historical panel height minus the chrome row, so the default
    /// (chrome shown) keeps the exact existing geometry and hiding
    /// the chrome bar reclaims its row from the viewport.
    fn panel_content_rows(&self) -> usize {
        let total = ((self.term_size.1 as usize * 2 / 5).clamp(5, 16))
            .min(self.term_size.1.saturating_sub(4).max(5) as usize);
        total.saturating_sub(1)
    }

    /// Whether the AI panel's chrome bar (top border title with the
    /// native session id, provider/model chip and status) is shown.
    pub(super) fn ai_chrome_shown(&self) -> bool {
        self.chrome_bar_enabled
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
            if let Some(pad) = render::right_align_pad(status, &indicator, width) {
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
            if let Some(pad) = render::right_align_pad_width(used, &indicator, width) {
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

    fn handle_mouse(&mut self, m: MouseEvent) {
        // The shortcut grid overlay owns the mouse while open:
        // clicks select tiles, the wheel scrolls the grid, and
        // nothing reaches the document or AI panel behind it.
        if self.shortcut_grid.is_some() {
            self.handle_shortcut_grid_mouse(m);
            return;
        }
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
                    if self.selection.is_some() {
                        self.clear_selection();
                    }
                    self.last_click = None;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if self.press_begin(m) {
                        return;
                    }
                    self.last_click = None;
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
        // The AI panel owns the mouse while it is open,
        // with one exception: the wheel over the
        // code/outline view above the panel scrolls that
        // view (Jojo, 2026-12-11 — the view must remain
        // scrollable while the panel is open). The wheel
        // over the panel itself scrolls the transcript, a
        // click on a thinking header toggles it, and no
        // other gesture reaches the rows behind it.
        //
        // Use the panel's drawn bounds so wheel routing follows the frame
        // even when the terminal dimensions and the last draw disagree.
        if self.ai.open {
            match m.kind {
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    let delta = if m.kind == MouseEventKind::ScrollDown { 3 } else { -3 };
                    let pos = (m.column, m.row).into();
                    let (x, y) = self.content_origin();
                    let outline_end = self.ai.outer_rect.map_or_else(
                        || y.saturating_add(self.content_height() as u16),
                        |rect| rect.y,
                    );
                    let outline = Rect::new(
                        x, y, self.content_width(), outline_end.saturating_sub(y),
                    );
                    if self.ai.outer_rect.is_some_and(|rect| rect.contains(pos)) {
                        self.ai_scroll(delta);
                    } else if outline.contains(pos) {
                        self.scroll_by(delta as isize);
                    }
                }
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
                            find_bar::BarButton::Prev => self.cycle_match(-1),
                            find_bar::BarButton::Next => self.cycle_match(1),
                            find_bar::BarButton::Close => self.close_find_bar(true),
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


mod ai_panel;
mod edit_session;
mod find_bar;
mod mouse;
mod prefs;
mod render;
mod repository;
mod shortcut_grid;
mod terminal;
pub use terminal::run;

#[cfg(test)]
mod tests;

//! The AI ask panel's app-side behaviour: the panel
//! state and transcript, the ask-target snapshot,
//! context assembly for the three policies, the
//! provider/model switcher and the add-provider
//! form, and the panel's rendering. The conversation
//! lifecycle — send, the event drain, the NEED fetch
//! loop — lives in the panel's `Session` (see
//! `gev_ai::session`); the panel drives it
//! (`poll_ai_events`) and applies its outcomes to the
//! transcript, deciding nothing itself. The wire
//! protocol and client live in `crate::ai`; the
//! research logger is `crate::ailog`.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use rrg::model::Section;

use crate::ai;
use crate::ailog;
use crate::commands::{self, CommandId};
use crate::keybindings;
use crate::model::{Node, Path, RowKind};

use self::config::{ai_setup_notice, key_setup_hint};
use self::proposal::{AiProposal, EDIT_PROTOCOL_NOTE};
use self::providers::{PROVIDER_PRESETS, test_arm_pinned};
pub(super) use self::config::PendingSelect;
pub(super) use self::providers::{CredentialForm, FormField, ProviderForm};
pub(super) use self::settings::{SettingId, SettingsState};
#[cfg(test)]
pub(super) use self::settings::SETTING_ROWS;
use super::{make_live, render, Model};

/// Deterministic display abbreviation of the native
/// session id: its first 8 Unicode scalar values, plus
/// `…` when the id is longer. It is a pure view of the
/// native id (never a separate identity), so gevh can
/// reproduce the same label from the session id. The
/// complete id stays in `Session` and in the log.
pub(super) fn short_session_id(id: &str) -> String {
    let count = id.chars().count();
    if count <= 8 {
        id.to_string()
    } else {
        let tail: String = id.chars().skip(count - 8).collect();
        format!("…{tail}")
    }
}

/// One entry of the AI panel's transcript (see
/// `crate::ai` for the protocol and client). The
/// transcript is the panel's display record; the API
/// history in the panel's `Session` (see
/// `gev_ai::session`) is the wire record —
/// the two are kept in step by the send/finalize
/// paths, not by construction.
#[derive(Debug, Clone)]
pub(super) enum AiEntry {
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
    pub(super) open: bool,
    /// The conversation's engine-owned lifecycle
    /// state (A5b; see `gev_ai::session`):
    /// the resolved config snapshot (a fresh load
    /// each open, so an `ai.toml` edit takes effect
    /// on the next open), the API history, the
    /// in-flight request, the NEED loop counters,
    /// the soft-cap gate and the research-logging
    /// group. The panel holds no shadow of any of
    /// it — reads and writes go through the session.
    pub(super) session: ai::Session,
    /// The transcript the panel renders.
    pub(super) entries: Vec<AiEntry>,
    /// The follow-up input's text (one logical line;
    /// rendered wrapped to at most three lines).
    pub(super) input: String,
    /// The input cursor, as a char index into `input`.
    pub(super) input_cursor: usize,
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
    pub(super) target: Option<ai::Target>,
    pub(super) target_path: Option<Path>,
    /// The pending A8i proposal from the last
    /// completed turn, when its reply extracted to
    /// one complete fenced block against a selection
    /// target (see `AiProposal`). A proposal only
    /// stays pending while the user is typing a
    /// follow-up (auto-land, Amendment 4); Enter on
    /// an emptied input then applies it as a draft.
    proposal: Option<AiProposal>,
    /// Transcript entry indices of the in-flight turn's
    /// thinking / answer, while streaming.
    thinking_entry: Option<usize>,
    answer_entry: Option<usize>,
    /// The in-flight turn's shared outcome-disposition
    /// sink (gev-ai's `AnswerSink`, PG1): fed every
    /// outcome alongside the transcript effects, reset
    /// at each dispatch. A Final turn's proposal text
    /// comes from the sink's committed answer, so the
    /// panel and the CLI agree on what the answer was;
    /// the transcript entries stay the panel's own.
    answer_sink: ai::AnswerSink,
    /// The panel's inner rect from the last draw (the
    /// mouse hit test's ground truth).
    pub(super) rect: Option<Rect>,
    /// The panel's outer rect from the last draw (the
    /// title row included): the text selection's panel
    /// region and the chip click's frame.
    pub(super) outer_rect: Option<Rect>,
    /// Thinking-header rows from the last draw:
    /// (terminal row, entry index).
    pub(super) thinking_hits: Vec<(u16, usize)>,
    /// Switcher-dropdown rows from the last draw:
    /// (terminal row, dropdown item) — a plain
    /// click on a row is the mouse twin of Enter
    /// on it (A6g completion follow-up 3).
    pub(super) dropdown_hits: Vec<(u16, DropItem)>,
    /// Provider-form rows from the last draw:
    /// (terminal row, form field) — a plain click
    /// on a row focuses it, cycles a choice row, or
    /// triggers a key-action row (follow-up 3).
    pub(super) form_hits: Vec<(u16, FormField)>,
    /// The chip's provider/model segment spans
    /// from the last draw: (first column, one past
    /// the last column) on the panel's title row —
    /// a click on the provider segment opens the
    /// provider dropdown, a click on the model
    /// segment opens the model dropdown
    /// (follow-up 4).
    pub(super) chip_provider_span: Option<(u16, u16)>,
    pub(super) chip_model_span: Option<(u16, u16)>,
    /// The manual model-entry prompt, while open
    /// (follow-up 4).
    pub(super) model_entry: Option<ModelEntryForm>,
    /// Transcript line count / visible lines at the
    /// last draw — the scroll arithmetic's inputs.
    last_total: usize,
    pub(super) last_visible: usize,
    /// The provider set the panel works with: the
    /// `ai.toml` list (refreshed at every open) merged
    /// with any providers the panel itself added that
    /// live in state (the file's entries win name
    /// clashes).
    pub(super) providers: Vec<ai::Provider>,
    /// The shared system-prompt layer from `ai.toml`,
    /// carried into every resolved config.
    system_extra: String,
    /// The initial-context policy from `ai.toml`'s
    /// `context_policy` key, refreshed at every open
    /// and carried into every resolved config (see
    /// `ai::ContextPolicy`).
    context_policy: ai::ContextPolicy,
    /// Index into `providers` of the active provider.
    pub(super) active_provider: usize,
    /// The C1 profile this panel resolved under at
    /// the last open (the built-in `default` unless
    /// the editor's assignment names another):
    /// refreshed by `ai_reresolve` at every open and
    /// by scoped selection writes. Its fields — not
    /// `ai.toml`'s, not the state slice's — are the
    /// behavioral layer for every config the panel
    /// installs while it stands.
    pub(super) profile: gev_ai::profile::Profile,
    /// Why the assigned profile could not be loaded
    /// at the last open, when it could not: the panel
    /// installs the blocked stand-in and refuses
    /// (D4), exactly as for a blocked provider.
    pub(super) profile_error: Option<String>,
    /// The profile identity the current CONVERSATION
    /// is BOUND to (C1.5; E1 set it at first load,
    /// E2/N1 corrected the lifetime): set when a
    /// conversation's first profile load resolves
    /// it, preserved across panel reopens while the
    /// conversation stands — an assignment change
    /// cannot switch an existing conversation — and
    /// RELEASED when the conversation is genuinely
    /// reset (`clear_ai_conversation`), so the next
    /// conversation binds afresh from the
    /// then-current assignment.
    pub(super) bound_profile: Option<String>,
    /// The config the shared gev-ai resolver produced
    /// at the last resolution under the profile
    /// regime (a real config, or the blocked stand-in
    /// for a profile error / undefined provider /
    /// blocked provider). Under a named profile the
    /// panel installs THIS — the resolver is
    /// authoritative; the panel never rebuilds a
    /// config from its provider index under a named
    /// profile (E1/B1–B2: the index-driven rebuild
    /// was the substitution path).
    pub(super) resolved_cfg: Option<ai::AiConfig>,
    /// A session-only model pick under a named
    /// profile (provider, model): announced as
    /// unsaved, applied to exactly the next turn by
    /// the freshness gate after it adopts the fresh
    /// profile resolution, then consumed (E1: a
    /// session-only selection must not be silently
    /// reverted by the gate it was announced under).
    pub(super) pending_override: Option<(String, Option<String>)>,
    /// The selection block armed at the last open
    /// (A6d follow-up): the explicitly selected
    /// provider was rejected for an invalid
    /// authentication definition, so the session's
    /// config is the blocked stand-in and sends
    /// refuse. Re-derived from a fresh load at every
    /// open (a repaired definition lifts it there);
    /// an explicit provider selection supersedes it
    /// (see `ai_apply_provider`).
    selection_block: Option<ai::SelectionBlock>,
    /// A7f.2 fail-closed state: the open-time
    /// reconcile could not read the fresh AI slice
    /// reliably, so the panel must not resolve or
    /// send from its stale slice. While this is
    /// `Some`, `ai_apply_provider` installs only
    /// the blocked stand-in and the credential
    /// prompt stays shut; the value is the
    /// failure's wording for the transcript.
    /// Cleared by the next successful reconcile or
    /// state reload.
    pub(super) state_unreliable: Option<String>,
    /// The provider/model switcher dropdown, while open.
    pub(super) dropdown: Option<AiDropdown>,
    /// The highlighted row of the local-command
    /// suggestions (C3.1): an index into the current
    /// `commands::search` result for the input,
    /// clamped where used. Reset to 0 on every
    /// input edit, so editing refreshes the
    /// suggestions from the top.
    pub(super) cmd_selected: usize,
    /// Command mode dismissed for the current input
    /// text (C3.1): Esc hides the suggestions
    /// without touching the input or the
    /// conversation, and Enter then sends the text
    /// literally, as an ordinary message. Any input
    /// edit clears it — editing re-arms command
    /// mode.
    pub(super) cmd_dismissed: bool,
    /// The latest command-mode refusal notice
    /// (C3.1 E1/B4): a compact mirror of the
    /// notice `ai_notice` put in the transcript,
    /// held here so the suggestion area — which
    /// replaces the transcript while command mode
    /// is active — can render it immediately
    /// instead of the refusal landing invisibly
    /// behind the suggestions. Cleared by any input edit, by
    /// Tab completion, by Esc dismissal (the
    /// transcript takes over) and by a successful
    /// execution.
    pub(super) cmd_notice: Option<String>,
    /// The user explicitly navigated the command
    /// suggestions (Up/Down) for the current input
    /// (C3.1 E1, Jojo's destructive-command
    /// ruling): one of the three routes that may
    /// execute a destructive command, alongside an
    /// exact token and Tab completion
    /// (`cmd_completed`). Reset by any input edit.
    pub(super) cmd_navigated: bool,
    /// The current input was completed with Tab
    /// for the current text (C3.1 E1, the
    /// destructive-command ruling's completion
    /// route). Reset by any input edit.
    pub(super) cmd_completed: bool,
    /// The inline settings view (C3.2), while open:
    /// it replaces the transcript area and owns the
    /// panel's keys (see `SettingsState`).
    pub(super) settings: Option<SettingsState>,
    /// The in-flight `GET /models` receiver, and the
    /// provider name it was fetched for.
    models_rx: Option<Receiver<Result<Vec<ai::ModelInfo>, String>>>,
    models_for: Option<String>,
    /// Model lists fetched this session, per provider
    /// name (errors cached too: a failed provider is
    /// not re-fetched on every dropdown open).
    pub(super) models_cache: Vec<(String, Result<Vec<ai::ModelInfo>, String>)>,
    /// The add-provider form, while open.
    pub(super) form: Option<ProviderForm>,
    /// The stored-credential form, while open
    /// (A6g step 3): masked key entry for one
    /// stored provider's credential, driven
    /// through the management layer's credential
    /// wrappers. The key lives here only while
    /// the form is open and is never rendered,
    /// logged, or persisted by the panel.
    pub(super) credential_form: Option<CredentialForm>,
    /// A provider selection whose management-layer
    /// write reported Pending (A6g step 2): the
    /// pick — and the removal-block lift it may
    /// carry — is retried on the poll path until
    /// it lands, fails, or the attempt budget runs
    /// out and the failure is announced. The
    /// session-side selection stands meanwhile
    /// (the historical preference behaviour); only
    /// the disk record is outstanding.
    pub(super) pending_select: Option<PendingSelect>,
    /// The in-flight connection test's receiver
    /// (A6g step 4): the test runs on a thread
    /// (it performs real HTTP) and reports back
    /// the provider name it tested with its
    /// two-step report.
    test_rx: Option<Receiver<(String, ai::ConnectionReport)>>,
    /// The provider a removal is armed for (A6g
    /// step 4): the first Delete press arms,
    /// a second Delete on the same provider
    /// removes. Any other dropdown key disarms.
    remove_arm: Option<String>,
    /// The provider a connection test is armed
    /// for (A6g step 4): the first Ctrl+T press
    /// discloses the possibly-billable chat step
    /// and arms; a second Ctrl+T on the same
    /// provider runs the test. Any other dropdown
    /// key disarms.
    test_arm: Option<String>,
    /// Display text of the key that armed the connection test
    /// (effective binding in the panel, or Ctrl+T in the fixed
    /// dropdown), so the disclosure instructs the binding the user
    /// actually pressed even after a rebinding.
    test_arm_key: String,
    /// The remove arm's disclosure presentation
    /// (C3.1 E3): (provider name, terminal width,
    /// terminal height) of the draw that rendered
    /// the complete essential removal disclosure,
    /// recorded by the draw itself
    /// (`note_disclosure_presentations`). Only a
    /// presentation for the armed target at the
    /// current size authorizes the second Delete.
    /// Cleared wherever `remove_arm` is armed,
    /// replaced or cleared.
    remove_arm_shown: Option<(String, u16, u16)>,
    /// The test arm's disclosure presentation:
    /// the same record for the connection test's
    /// charge disclosure, authorizing the second
    /// Ctrl+T. Cleared wherever `test_arm` is
    /// armed, replaced or cleared.
    test_arm_shown: Option<(String, u16, u16)>,
    /// The key-setup notice has been shown for the
    /// current panel open (it is a notice inside the
    /// panel now, once per open — the panel itself
    /// always opens, so providers stay reachable).
    setup_notice_shown: bool,
    /// The `log_dir` from the most recent `ai.toml`
    /// load (the `GEV_AI_LOG_DIR` env var beats it
    /// when the logger is created). The logger itself,
    /// once created, is attached to the session.
    log_dir_cfg: Option<String>,
}

/// Which list the switcher dropdown is showing
/// (follow-up 4, Jojo: "make add provider a drop
/// down menu; make the model selection a separate
/// drop down menu after it"): the switcher is
/// THREE lists behind one widget — the provider
/// list, the model list for the active provider,
/// and the add-provider preset menu. Tab (or →)
/// moves provider → model, Tab (or ←) moves back;
/// the preset menu is reached from the provider
/// list's "+ add provider…" row and Esc returns
/// to the provider list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DropMode {
    Providers,
    Models,
    Presets,
}

/// The switcher dropdown's state: which list it
/// shows, a filter typed over the model list, and
/// the selected row's index into the item list
/// (see `Model::dropdown_items`).
#[derive(Debug)]
pub(super) struct AiDropdown {
    pub(super) mode: DropMode,
    filter: String,
    selected: usize,
}

/// One selectable row of the switcher dropdown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum DropItem {
    /// A provider (index into `AiPanel::providers`).
    Provider(usize),
    /// The "+ add provider…" row (provider list):
    /// opens the preset menu.
    AddProvider,
    /// The "replace key" row (follow-up 3): shown
    /// only while the ACTIVE provider is a Stored
    /// one — Enter/click opens its masked
    /// credential entry in replace mode.
    ReplaceKey,
    /// A model (index into the active provider's
    /// fetched list).
    Model(usize),
    /// The current effective model, shown alone when
    /// the fetch failed.
    CurrentModel,
    /// A preset in the add-provider menu
    /// (follow-up 4): an index into
    /// `PROVIDER_PRESETS`. Only presets that are
    /// NOT already set up ever appear.
    Preset(usize),
    /// The preset menu's "Custom…" row: opens the
    /// reduced custom add form.
    CustomAdd,
    /// The model list's "type a model name…" row
    /// (follow-up 4): shown when discovery failed
    /// or offered nothing — opens the single-field
    /// manual model entry.
    ManualModel,
}

/// The manual model-entry prompt's state
/// (follow-up 4): one text field, opened from the
/// model dropdown when discovery could not supply
/// a list. Confirming saves the typed model
/// through the same per-provider persistence a
/// model pick uses.
#[derive(Debug)]
pub(super) struct ModelEntryForm {
    text: String,
    cursor: usize,
}

/// Whether a definition IS a preset provider
/// (follow-up 4): its name or its endpoint
/// Collapse runs of whitespace to single spaces:
/// a phrase wrapped across rendered rows reads
/// as the phrase a user scanning the wrapped
/// text sees.
fn squash_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text the frame buffer actually holds over
/// `area`, whitespace-squashed (C3.1 E3): the
/// buffer is the ground truth of what the draw
/// put on screen — composed, wrapped, windowed
/// and clipped — so a disclosure found here was
/// genuinely presented, and one not found was
/// not, whatever any geometry prediction says.
/// Wide graphemes are reconstructed from their
/// leading cell only (C3.1 E4): ratatui resets
/// the cells a wide grapheme covers, and a reset
/// cell's symbol is a space, so concatenating
/// every cell spaced the glyphs apart
/// (`模 型 …`) and a wide-character name never
/// matched its own disclosure. The cells a
/// symbol's display width covers after its own
/// are its continuation cells and are skipped.
fn rendered_area_text(frame: &mut Frame, area: Rect) -> String {
    let buf = frame.buffer_mut();
    let mut out = String::new();
    for y in area.y..area.y.saturating_add(area.height) {
        let mut continuation = 0usize;
        for x in area.x..area.x.saturating_add(area.width) {
            if continuation > 0 {
                continuation -= 1;
                continue;
            }
            let symbol = buf[(x, y)].symbol();
            out.push_str(symbol);
            continuation = UnicodeWidthStr::width(symbol).saturating_sub(1);
        }
        out.push(' ');
    }
    squash_ws(&out)
}

impl AiPanel {
    /// A request is streaming in.
    pub(super) fn streaming(&self) -> bool {
        self.session.streaming()
    }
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

impl Model {
    /// A right-click at `(column, row)`: when it lands
    /// inside an active outline text selection (and
    /// the panel is closed and the find bar is shut),
    /// ask about the selection — `open_ai_panel`
    /// snapshots it as the target, exactly as pressing
    /// `a` with a selection does. Returns true when it
    /// fired; a right-click anywhere else, or with no
    /// selection, does nothing at all.
    pub(super) fn ai_ask_from_selection_at(&mut self, column: u16, row: u16) -> bool {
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
    pub(super) fn open_ai_panel(&mut self) {
        let _ = ai::ensure_template();
        // The selection snapshot, taken at the
        // open: it is both a fresh conversation's
        // initial target and the yardstick a
        // selection-triggered reopen is measured
        // against. (While the panel stays open with
        // no turn sent, outline gestures keep the
        // target following the selection — see
        // `ai_follow_selection`.)
        let sel_snapshot = self.selection_target();
        // A7f.2: reconcile the held AI slice against
        // the fresh state file before anything
        // builds on it — another process's provider
        // removal and selection block must be in
        // force at this open (the W1 window), and an
        // unreadable state file fails the open
        // closed rather than resolving from stale
        // security state.
        self.ai_reconcile_state_at_open();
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
            // E2/N1: the replacement is cleared AFTER
            // the reconcile and BEFORE this open's
            // resolution — clearing releases the old
            // conversation's profile binding, and the
            // fresh conversation must be resolved
            // under the current assignment, not the
            // replaced conversation's binding.
            // E3: the boundary does not depend on
            // history being non-empty — a
            // different-selection open replaces an
            // EMPTY conversation too, and the released
            // binding must not govern a conversation
            // it was never part of. Conversation
            // identity is the boundary itself, not a
            // proxy like turns already sent. (A plain
            // open with no selection never lands here
            // and preserves the binding, as before.)
            let same = match &self.ai.target {
                Some(old) if old.selection => old.ranges() == new_target.ranges(),
                _ => false,
            };
            if !same {
                self.clear_ai_conversation();
            }
        }
        // A fresh load on every open: an ai.toml edit
        // takes effect on the next open. Providers the
        // panel itself added that live in state join
        // the file's list through the engine's merge
        // (the file wins name clashes).
        let (selected, auth_errors, requested) = self.ai_reresolve();
        if self.ai.session.history_is_empty() {
            // An active outline selection is the ask
            // target when there is one (snapshotted
            // here, at the open; until the first send
            // the follow keeps it tracking the live
            // selection, and once a conversation has
            // started its target no longer moves);
            // else the cursor's section or gap block.
            let (target, path) =
                sel_snapshot.unwrap_or_else(|| self.ai_target());
            self.ai.target = Some(target);
            self.ai.target_path = path;
        }
        self.ai.open = true;
        self.ai.follow = true;
        self.ai.setup_notice_shown = false;
        // The credential store the persisted policy
        // selects (A6e-E4) is installed before
        // logging starts, so the logger's secret
        // registration and the session-start record
        // resolve stored providers live too.
        self.ai_store_ensure();
        // Research logging, when configured, starts
        // (once) here and announces itself with one
        // transcript line per open.
        self.ai_log_ensure();
        if let Some(log) = self.ai.session.logger() {
            let dir = log.session_dir().display().to_string();
            self.ai_notice(format!("research logging on → {dir}"));
        }
        // Provider entries the loader rejected for an
        // invalid authentication shape (A6d) are
        // surfaced, one notice each: a rejected
        // provider must never just be silently absent
        // from the switcher.
        for error in &auth_errors {
            self.ai_notice(format!("ai.toml: {error}"));
        }
        // The selection's fate, stated once at open
        // (A6d follow-up). A blocked selection says
        // sending is off and how it comes back on. A
        // selection lost for any other reason (the
        // provider was deleted or renamed) keeps its
        // historical fallthrough — but the substitute
        // is named, so the switch is never silent.
        if let Some(block) = &selected.selection_block {
            self.ai_notice(format!(
                "the selected provider \"{}\" can't be used — sending is blocked until its definition is repaired or you select another provider (Ctrl+P)",
                block.provider_name
            ));
        } else if let Some(requested) = &requested {
            if selected.provider_name != *requested {
                self.ai_notice(format!(
                    "selected provider \"{requested}\" is unavailable — \"{}\" is active instead",
                    selected.provider_name
                ));
            }
        }
        // The panel always opens — a missing key is a
        // notice inside it (and sends refuse), never a
        // locked door: the provider switcher must stay
        // reachable precisely when the configured
        // provider is unusable.
        if let Some(cfg) = self.ai.session.config().cloned() {
            // A Stored provider whose credential is
            // simply ABSENT is the one case this notice
            // must not pre-empt (A6g completion
            // follow-up 2): the provider-driven check
            // below opens the masked key entry for it,
            // and a "key not set" lecture in front of
            // that prompt contradicts the flow — on a
            // clean configuration this is the shipped
            // default provider's first-run experience.
            // Absence wears two shapes here: a store
            // is installed and the credential is not
            // in it (CredentialAbsent), or no backend
            // has been chosen yet (see
            // ai_no_backend_chosen), where nothing
            // has ever been stored. The truthful
            // notice for the cancel case is the
            // prompt's own. Every other class (store
            // unavailable, env missing, …) keeps this
            // notice, and the check below adds its
            // own class report.
            let resolution = ai::resolve_key_live(
                &cfg,
                self.ai.session.credential_store().map(|s| s.as_ref()),
            );
            let absent_stored = cfg.auth == ai::AuthMethod::Stored
                && (resolution == ai::KeyResolution::CredentialAbsent
                    || (resolution == ai::KeyResolution::StoreUnavailable
                        && self.ai_no_backend_chosen()));
            if cfg.wants_key() && self.ai_key_for(&cfg).is_none() && !absent_stored {
                self.ai_notice(ai_setup_notice(&cfg));
                self.ai.setup_notice_shown = true;
            }
        }
        // The panel opening on a provider is a
        // selection of it (A6g completion): a
        // stored provider whose credential is
        // absent gets the masked key entry
        // automatically — unless a selection block
        // is armed, in which case no listed
        // provider's state may drive anything. A
        // failed open-time reconcile (A7f.2) shuts
        // the prompt for the same reason: nothing
        // provider-shaped may be driven from state
        // whose fresh contents are unknown.
        if selected.selection_block.is_none() && self.ai.state_unreliable.is_none() {
            let idx = self.ai.active_provider;
            self.ai_maybe_prompt_credential(idx);
        }
    }

    /// Create the research logger when a log
    /// directory is configured (the env var beats
    /// `ai.toml`; see `crate::ailog`) and record the
    /// session's start. Runs at panel open; once a
    /// logger exists it is kept for the whole gev
    /// session. With nothing configured — the default
    /// — this is a no-op and no file is ever created.
    fn ai_log_ensure(&mut self) {
        if self.ai.session.logger().is_some() {
            return;
        }
        let Some(dir) = ailog::resolve_log_dir(self.ai.log_dir_cfg.as_deref()) else {
            return;
        };
        // The bootstrap itself — create, scrub-secret
        // registration, the session_start record — is
        // the shared gev-ai helper (PG1); this host
        // keeps its directory resolution, its key
        // resolution, and its own extra record fields.
        // All key resolution lives inside the closure:
        // it runs only after the logger has been
        // created, so an uncreatable log directory
        // causes no credential access at all (E1).
        let Some(logger) = ailog::bootstrap_logger(&dir, self.ai.session.id(), || {
            let cfg = self.ai.session.config().cloned().unwrap_or_default();
            // The keys, handed over only so the logger
            // can scrub them out of anything it records.
            let mut secrets: Vec<Option<String>> = self
                .ai
                .providers
                .iter()
                .map(|p| self.ai_provider_key_for(p))
                .collect();
            secrets.push(self.ai_key_for(&cfg));
            let record = ailog::session_start_record(
                &cfg,
                env!("CARGO_PKG_VERSION"),
                self.ai_key_for(&cfg).is_some(),
                &dir.display().to_string(),
                serde_json::json!({
                    "file": {
                        "path": self.path,
                        "language": self.outline.lang,
                    },
                    // The current conversation title, when one
                    // is established (e.g. logging enabled after
                    // the first accepted question): null when
                    // none is, never the filename presentation
                    // fallback.
                    "title": self.ai.session.title(),
                    // The current repository metadata (full
                    // paths and commit id), or null when
                    // unavailable. Independent of the
                    // conversation title and the native
                    // session identity.
                    "repository": crate::repo::repository_json(self.repo.as_ref()),
                }),
            );
            (secrets, record)
        }) else {
            return;
        };
        self.ai.session.attach_logger(logger);
    }

    /// Push a panel-level notice and stick the
    /// transcript to its bottom. While the settings
    /// view is open it is the active interface, so
    /// the notice is ALSO mirrored into its pinned
    /// feedback (C3.2 E1/B3): a selector opened from
    /// settings reports its persistence failure
    /// through this path, and a transcript-only
    /// notice is invisible until the user leaves
    /// the view — the failure must be visible in
    /// the interface the user is looking at, beside
    /// the (unchanged) old effective value.
    fn ai_notice(&mut self, text: String) {
        if let Some(s) = &mut self.ai.settings {
            s.mirror_notice(&text);
        }
        self.ai.entries.push(AiEntry::Notice(text));
        self.ai.follow = true;
    }

    /// Drop the conversation's contents — history,
    /// transcript, target, any in-flight request —
    /// without a word. Only the conversation goes —
    /// and with it, its profile binding (E2/N1): the
    /// binding is conversation-lifetime, so a genuine
    /// reset RELEASES it (a deleted bound profile can
    /// no longer refuse every future conversation)
    /// and the next conversation binds afresh at its
    /// first resolution — the open's reconcile-then-
    /// resolve, or the freshness gate's bind path for
    /// a send in the still-open panel — from the
    /// then-current assignment. The pending
    /// session-only override was the old
    /// conversation's next turn, and the resolved
    /// config was its resolution; both go too. The
    /// binding is deliberately NOT re-taken here: an
    /// assignment change may stand in the state file
    /// not yet reconciled into this process, and a
    /// binding taken from stale state would stand
    /// for the whole next conversation.
    fn clear_ai_conversation(&mut self) {
        // The engine-owned half (history, the
        // in-flight request, the loop counters, the
        // log turn's cancelled close) is the session's;
        // the display half is dropped here.
        self.ai.session.reset();
        self.ai.entries.clear();
        self.ai.target = None;
        self.ai.target_path = None;
        self.ai.proposal = None;
        self.ai.thinking_entry = None;
        self.ai.answer_entry = None;
        self.ai.dropdown = None;
        self.ai.form = None;
        self.ai.credential_form = None;
        self.ai.bound_profile = None;
        self.ai.pending_override = None;
        self.ai.resolved_cfg = None;
        // E3: the discarded conversation's error
        // state goes with it — a profile load error
        // and an armed removal block describe the
        // conversation that was just dropped, and
        // the next conversation re-derives both from
        // the current assignment at its first
        // resolution. (The installed session config
        // itself cannot be uninstalled — the engine
        // has no such operation — but the freshness
        // gate's bind path now runs before any check
        // against it, so it can no longer govern a
        // conversation it was installed for another
        // binding.)
        self.ai.profile_error = None;
        self.ai.selection_block = None;
        self.ai.profile = gev_ai::profile::Profile::builtin_default();
    }

    /// Reset the AI conversation (a reload adopted a
    /// changed file: the conversation's context
    /// describes the old text). An in-flight request is
    /// cancelled; the panel, if open, keeps a notice.
    pub(super) fn reset_ai_conversation(&mut self) {
        let had = !self.ai.session.history_is_empty() || !self.ai.entries.is_empty();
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
    pub(super) fn ai_target(&self) -> (ai::Target, Option<Path>) {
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

    /// The ask target for the active outline
    /// selection, when there is one: the selection
    /// snapshotted as source ranges (see
    /// `selection_ranges`), with the containing
    /// section — when the whole span sits inside one —
    /// as its outline marker and its `(in …)` name.
    /// `None` when no outline selection is active or it
    /// covers no source lines.
    ///
    /// Two selection sources feed this one path, and
    /// every consumer (the panel open, the follow, the
    /// send) reads targets from here alone: a
    /// rendered-text selection contributes its covered
    /// rows' ranges, and a structural selection contributes its full source range.
    pub(super) fn selection_target(&self) -> Option<(ai::Target, Option<Path>)> {
        let ranges = match &self.selection {
            Some(sel) => {
                if sel.region != crate::textsel::SelRegion::Outline {
                    return None;
                }
                self.selection_ranges(sel)
            }
            None => vec![self.view_selection_range()?],
        };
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
            _ => match self.ai.session.config().map(|c| c.context_policy) {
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
        _cfg: &ai::AiConfig,
    ) -> String {
        let (_, visible) = self.ai_view_text();
        let kept = ai::subtract_visible(&t.ranges(), &visible);
        let attached: usize = kept.iter().map(|&(a, b)| b - a + 1).sum();
        format!(
            "folded view · {} rows · selection · lines {}–{} · {} of {} lines attached · {} tokens",
            rows,
            t.start_line,
            t.end_line,
            attached,
            t.total_lines(),
            ai::fmt_tokens(est)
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
                    "folded view · {} rows · target: {} (reference only) · {} tokens",
                    rows,
                    phrase,
                    ai::fmt_tokens(est)
                )
            }
            None => format!(
                "folded view · {} rows · {} tokens",
                rows,
                ai::fmt_tokens(est)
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
                "folded view · {} rows · {} tokens",
                rows,
                ai::fmt_tokens(est)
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
    pub(super) fn ai_pending_messages(&self, question: &str) -> Vec<ai::ChatMessage> {
        let Some(cfg) = self.ai.session.config() else {
            return Vec::new();
        };
        let mut messages = vec![ai::ChatMessage::system(ai::system_content(cfg))];
        messages.extend(self.ai.session.history().iter().cloned());
        if self.ai.session.history_is_empty() {
            if let Some(t) = &self.ai.target {
                let mut first = match cfg.context_policy {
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
                // A8i (modeless): a selection target
                // also carries the edit protocol note,
                // appended host-side to the first user
                // message — under every policy, since
                // it rides the assembled message, and
                // inside the token estimate, since the
                // preview assembles through here too.
                // The system message is untouched.
                if t.selection {
                    first.push_str(EDIT_PROTOCOL_NOTE);
                }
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
    pub(super) fn ai_preview(&self) -> String {
        let Some(cfg) = self.ai.session.config() else {
            return String::new();
        };
        if self.ai.streaming() {
            return "asking…".to_string();
        }
        // A8i: a pending proposal owns the line —
        // the next Enter does not send, it lands
        // the draft, and the line says so before
        // the key is pressed. (A proposal is only
        // pending when the input was non-empty at
        // the reply's completion — otherwise it
        // auto-landed, Amendment 4.)
        if self.ai.proposal.is_some() {
            return "draft ready — Enter to review it in the editor · Esc discards the proposal"
                .to_string();
        }
        if cfg.wants_key() && self.ai_key_for(cfg).is_none() {
            return format!(
                "{} · key not set — {}, or Ctrl+P to switch provider",
                cfg.provider_name,
                key_setup_hint(cfg)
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
        let base = if self.ai.session.history_is_empty() {
            match cfg.context_policy {
                ai::ContextPolicy::View => self.ai_view_preview(est, cfg),
                ai::ContextPolicy::Folded => self.ai_folded_preview(est, cfg),
                ai::ContextPolicy::Full => match &self.ai.target {
                    Some(t) if t.selection => format!(
                        "selection · lines {}–{} · {} lines · {} tokens",
                        t.start_line,
                        t.end_line,
                        t.total_lines(),
                        ai::fmt_tokens(est)
                    ),
                    Some(t) => format!(
                        "{} · lines {}–{} · {} tokens",
                        ai::preview_target(t),
                        t.start_line,
                        t.end_line,
                        ai::fmt_tokens(est)
                    ),
                    None => format!("{} tokens", ai::fmt_tokens(est)),
                },
            }
        } else {
            format!("follow-up · {} tokens", ai::fmt_tokens(est))
        };
        if est > ai::SOFT_CAP_TOKENS {
            if self.ai.session.cap_warned() {
                format!("{base} · over the ~8k soft cap — Enter again to send anyway")
            } else {
                format!("{base} · over the ~8k soft cap")
            }
        } else {
            base
        }
    }

    /// The ask target as the research log's
    /// `turn_start` records it, under the effective
    /// config: under the view policy a non-selection
    /// ask has no target at all — the log records it
    /// as a document ask (no ranges, no breadcrumb),
    /// whatever the cursor snapshot holds.
    fn ai_target_info(&self, cfg: &ai::AiConfig) -> ailog::TargetInfo {
        let untargeted = cfg.context_policy == ai::ContextPolicy::View
            && !matches!(&self.ai.target, Some(t) if t.selection);
        if untargeted {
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
        }
    }

    /// Retarget the open panel onto the CURRENT
    /// outline selection (panel-selection fix). The
    /// open snapshots a target (see `open_ai_panel`),
    /// and from then until the first turn is
    /// dispatched this is what keeps the snapshot
    /// honest: when the user changes the selection in
    /// the outline, the panel's target — the one the
    /// preview line renders and the next send
    /// assembles — follows it; when a gesture clears
    /// the selection, a selection target falls back
    /// to the cursor's section or gap (a cursor
    /// target is left alone). The target shown is
    /// the target sent: the preview and
    /// `ai_pending_messages` both read `ai.target`,
    /// and sends take it as it stands when Enter is
    /// pressed.
    ///
    /// The guards are the semantics: no follow while
    /// a send is streaming (an in-flight turn keeps
    /// the target it was dispatched with), and no
    /// follow once the history is non-empty (a
    /// dispatched turn puts its question in the
    /// history at dispatch, so a started conversation
    /// owns its target — a different selection
    /// restarts it at the next open, as before).
    ///
    /// Called ONLY from the outline mouse gestures
    /// (drag growth/finalisation and the release that
    /// settles a click, in `mouse.rs`). Panel-side
    /// gestures, wheel scrolls and typing never call
    /// it: they leave the target untouched, exactly
    /// as the open-time snapshot behaved before this
    /// follow existed.
    pub(super) fn ai_follow_selection(&mut self) {
        if !self.ai.open || self.ai.streaming() {
            return;
        }
        if !self.ai.session.history_is_empty() {
            return;
        }
        match self.selection_target() {
            Some((target, path)) => {
                self.ai.target = Some(target);
                self.ai.target_path = path;
            }
            None => {
                if matches!(&self.ai.target, Some(t) if t.selection) {
                    let (target, path) = self.ai_target();
                    self.ai.target = Some(target);
                    self.ai.target_path = path;
                }
            }
        }
    }

    /// Send the input's question (Enter in the panel).
    /// The panel-side wrapper around
    /// `Session::send`: it resolves the question,
    /// assembles the pending messages with the
    /// panel's context gatherers, and builds the
    /// log's target record; the session runs the
    /// refusal checks, the soft-cap gate, the log
    /// turn start, the history push and the dispatch.
    /// Over the soft cap, the first Enter only arms
    /// the warning the preview line shows; the
    /// second sends.
    fn ai_send(&mut self) {
        if self.ai.streaming() || self.ai.session.config().is_none() {
            return;
        }
        // A8d (W2): no send under a configuration
        // another process has since changed — the
        // freshness gate re-resolves from fresh
        // state and refuses the turn on any
        // security-field difference, before the
        // question is even assembled.
        if !self.ai_freshness_gate() {
            return;
        }
        // A reset (reload) may have cleared the target
        // while the panel stayed open: recapture it for
        // the fresh conversation.
        if self.ai.session.history_is_empty() && self.ai.target.is_none() {
            let (target, path) = self
                .selection_target()
                .unwrap_or_else(|| self.ai_target());
            self.ai.target = Some(target);
            self.ai.target_path = path;
        }
        // A8i: the range-shape check — a selection
        // whose shape the v1 landing can't hold
        // refuses here, by name, before the question
        // is assembled or anything is transmitted.
        if let Err(notice) = self.ai_edit_shape_check() {
            self.ai_notice(notice);
            return;
        }
        let typed = self.ai.input.trim().to_string();
        let question = if typed.is_empty() {
            self.ai_default_question().to_string()
        } else {
            typed
        };
        let messages = self.ai_pending_messages(&question);
        let cfg = self.ai.session.config().cloned().unwrap_or_default();
        let info = self.ai_target_info(&cfg);
        match self.ai.session.send(&question, messages, &info) {
            ai::SendOutcome::Dispatched => {
                self.ai.entries.push(AiEntry::Question(question));
                self.ai.input.clear();
                self.ai.input_cursor = 0;
                self.ai.follow = true;
                self.ai.answer_sink = ai::AnswerSink::new();
                // A new turn supersedes any pending
                // proposal: it was the previous
                // turn's offer, and this send's
                // reply is the one that may replace
                // it.
                self.ai.proposal = None;
            }
            // The warning is armed in the session; the
            // preview line shows it. Nothing else
            // happens on this Enter.
            ai::SendOutcome::CapWarning { .. } => {}
            // The selection block (A6d follow-up): the
            // send refused in the engine, before any
            // endpoint was involved. The wording names
            // the cause — the selected provider's
            // invalid authentication definition — and
            // both ways out.
            ai::SendOutcome::Refused(ai::Refusal::SelectedProviderRejected) => {
                let detail = cfg
                    .selection_block
                    .as_ref()
                    .map(|b| format!("\"{}\" ({})", b.provider_name, b.reason))
                    .unwrap_or_else(|| format!("\"{}\"", cfg.provider_name));
                self.ai_notice(format!(
                    "sending is blocked: the selected provider {detail} has an invalid authentication definition — repair it in ai.toml, or press Ctrl+P to select another provider"
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::NoKey) => {
                self.ai_notice(ai_setup_notice(&cfg));
            }
            // The stored method's refusals (A6d; the
            // store is live since A6e-E4): the send
            // never goes out keyless and never borrows
            // another method — each store outcome gets
            // its own wording.
            ai::SendOutcome::Refused(ai::Refusal::StoreUnavailable) => {
                self.ai_notice(format!(
                    "{} uses a stored credential ({}), but the gevcard credential store isn't available — check the [gevcard] storage policy in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::CredentialAbsent) => {
                self.ai_notice(format!(
                    "no credential is stored under {} for {} — or press Ctrl+P to switch provider",
                    cfg.credential, cfg.provider_name
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::StoreDenied) => {
                self.ai_notice(format!(
                    "the credential store refused access to {} — or press Ctrl+P to switch provider",
                    cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::StoreCancelled) => {
                self.ai_notice(format!(
                    "credential access for {} was cancelled — or press Ctrl+P to switch provider",
                    cfg.provider_name
                ));
            }
            // The E4 stored outcomes: the credential
            // exists but is withheld — the store's
            // data is not trustworthy, the endpoint
            // moved away from the origin the
            // credential was bound to, or the
            // endpoint is not HTTPS. Each names its
            // cause and its fix; none of them sends.
            ai::SendOutcome::Refused(ai::Refusal::StoreIntegrity) => {
                self.ai_notice(format!(
                    "the credential store's data for {} is damaged or untrustworthy, so nothing was sent — the stored credential may need to be set up again, or press Ctrl+P to switch provider",
                    cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::OriginMismatch) => {
                self.ai_notice(format!(
                    "{} now points at {}, but its stored credential ({}) was bound to a different endpoint — a stored credential is never sent to a re-pointed endpoint; fix the provider's base_url in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.base_url, cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::InsecureDestination) => {
                self.ai_notice(format!(
                    "{} uses plain HTTP ({}), and a stored credential is only ever sent over HTTPS (loopback HTTP is fine) — change the provider's base_url to https:// in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.base_url
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::NoModel) => {
                self.ai_notice(format!(
                    "no model chosen for {} — press Ctrl+P and pick one",
                    cfg.provider_name
                ));
            }
            // The guard above returns first when no
            // config is resolved.
            ai::SendOutcome::Refused(ai::Refusal::NoConfig) => {}
        }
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
        // A stored provider's fetch resolves through
        // the installed store and runs under the
        // stored-auth transport discipline (A6e-E4:
        // the discovery request carries the
        // credential too, so its redirects are not
        // followed either).
        let key = self.ai_provider_key_for(&provider);
        let (tx, rx) = std::sync::mpsc::channel();
        if provider.auth == ai::AuthMethod::Stored {
            ai::spawn_models_stored(provider.base_url.clone(), key, tx);
        } else {
            ai::spawn_models(provider.base_url.clone(), key, tx);
        }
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

    /// The dropdown's current list (follow-up 4):
    /// the provider list unless a dropdown is open
    /// in another mode.
    fn dropdown_mode(&self) -> DropMode {
        self.ai
            .dropdown
            .as_ref()
            .map(|d| d.mode)
            .unwrap_or(DropMode::Providers)
    }

    /// Whether any provider is set up at all: the
    /// model dropdown exists only then, and the
    /// chip shows "-/-" for its model segment
    /// while none is (follow-up 4).
    fn has_provider(&self) -> bool {
        !self.ai.providers.is_empty()
    }

    /// Whether a real preset (an index into
    /// `PROVIDER_PRESETS` other than Custom) is
    /// already set up (follow-up 4): a provider in
    /// the effective list carries its name OR its
    /// endpoint. A set-up preset never appears in
    /// the preset menu — there is no menu path
    /// that ends in "provider already exists".
    fn preset_is_setup(&self, preset: usize) -> bool {
        let Some(preset) = PROVIDER_PRESETS.get(preset) else {
            return false;
        };
        if preset.base_url.is_empty() {
            return false;
        }
        self.ai.providers.iter().any(|p| {
            p.name == preset.name
                || p.base_url.trim_end_matches('/') == preset.base_url.trim_end_matches('/')
        })
    }

    /// The preset menu's rows (follow-up 4): every
    /// real preset that is NOT already set up,
    /// then "Custom…" — always present, even when
    /// every preset is set up.
    fn preset_menu_items(&self) -> Vec<DropItem> {
        let mut items: Vec<DropItem> = (0..PROVIDER_PRESETS.len())
            .filter(|i| !PROVIDER_PRESETS[*i].base_url.is_empty() && !self.preset_is_setup(*i))
            .map(DropItem::Preset)
            .collect();
        items.push(DropItem::CustomAdd);
        items
    }

    /// The dropdown's selectable rows for its
    /// current mode (follow-up 4):
    /// - Providers: every provider, the
    ///   add-provider row, and the replace-key row
    ///   (Stored active provider only, follow-up 3).
    /// - Models: the active provider's models that
    ///   match the filter; a failed fetch
    ///   contributes the current model plus the
    ///   manual-entry row; a pending one
    ///   contributes none (the status line says
    ///   "loading…").
    /// - Presets: the preset menu (see
    ///   `preset_menu_items`).
    pub(super) fn dropdown_items(&self) -> Vec<DropItem> {
        match self.dropdown_mode() {
            DropMode::Providers => {
                let mut items: Vec<DropItem> = (0..self.ai.providers.len())
                    .map(DropItem::Provider)
                    .collect();
                items.push(DropItem::AddProvider);
                if let Some(active) = self.ai.providers.get(self.ai.active_provider) {
                    if active.auth == ai::AuthMethod::Stored && !active.credential.is_empty() {
                        items.push(DropItem::ReplaceKey);
                    }
                }
                items
            }
            DropMode::Models => {
                if !self.has_provider() {
                    return Vec::new();
                }
                let mut items = Vec::new();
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
                    if models.is_empty() {
                        items.push(DropItem::ManualModel);
                    }
                } else if self.ai_models_err().is_some() {
                    items.push(DropItem::CurrentModel);
                    items.push(DropItem::ManualModel);
                }
                items
            }
            DropMode::Presets => self.preset_menu_items(),
        }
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

    /// Open the switcher on a given list, or switch
    /// the open switcher to it (follow-up 4). The
    /// selection lands on the list's natural first
    /// row: the active provider, the current model,
    /// the first menu entry. Opening the model list
    /// kicks off discovery for the active provider.
    fn ai_open_dropdown(&mut self, mode: DropMode) {
        let selected = match mode {
            DropMode::Providers => self.ai.active_provider,
            DropMode::Models => {
                let items = self.model_items_for_open();
                items
                    .iter()
                    .position(|i| matches!(i, DropItem::Model(_) | DropItem::CurrentModel))
                    .unwrap_or(0)
            }
            DropMode::Presets => 0,
        };
        self.ai.dropdown = Some(AiDropdown {
            mode,
            filter: String::new(),
            selected,
        });
        if mode == DropMode::Models {
            self.ai_fetch_models();
            // The fetch may have been cached already;
            // recompute the landing row against the
            // real item list.
            let items = self.dropdown_items();
            if let Some(d) = &mut self.ai.dropdown {
                d.selected = items
                    .iter()
                    .position(|i| matches!(i, DropItem::Model(_) | DropItem::CurrentModel))
                    .unwrap_or(0);
            }
        }
    }

    /// The model list's items as they would be with
    /// the dropdown in Models mode (the landing-row
    /// computation in `ai_open_dropdown`).
    fn model_items_for_open(&self) -> Vec<DropItem> {
        if !self.has_provider() {
            return Vec::new();
        }
        let mut items = Vec::new();
        if let Some(models) = self.ai_models_ok() {
            for i in 0..models.len() {
                items.push(DropItem::Model(i));
            }
            if models.is_empty() {
                items.push(DropItem::ManualModel);
            }
        } else if self.ai_models_err().is_some() {
            items.push(DropItem::CurrentModel);
            items.push(DropItem::ManualModel);
        }
        items
    }

    /// Move the open switcher to another list
    /// (follow-up 4: Tab/→ and Tab/← in the
    /// dropdown). The model list refuses to open
    /// while no provider is set up — it says so
    /// instead of opening an empty list. Switching
    /// lists never lifts a selection block: only
    /// an explicit provider selection does.
    fn ai_switch_dropdown_mode(&mut self, mode: DropMode) {
        if mode == DropMode::Models && !self.has_provider() {
            self.ai_notice(
                "no provider is set up yet — add one first (the + add provider… row)"
                    .to_string(),
            );
            return;
        }
        self.ai_open_dropdown(mode);
    }

    /// Open or close the PROVIDER dropdown (the
    /// panel chip's provider segment and Ctrl+P
    /// both land here; follow-up 4 split the
    /// switcher — the model list has its own
    /// toggle). While a request streams, switching
    /// is disabled — the status line says why.
    pub(super) fn ai_toggle_dropdown(&mut self) {
        if self.ai.form.is_some() || self.ai.credential_form.is_some() || self.ai.model_entry.is_some() {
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
        self.ai_open_dropdown(DropMode::Providers);
    }

    /// Open or close the MODEL dropdown (the chip's
    /// model segment; follow-up 4). It exists only
    /// once a provider is set up — with none, the
    /// chip shows "-/-" and this says why instead
    /// of opening.
    pub(super) fn ai_toggle_model_dropdown(&mut self) {
        if self.ai.form.is_some() || self.ai.credential_form.is_some() || self.ai.model_entry.is_some() {
            return;
        }
        if self.ai.dropdown.as_ref().map(|d| d.mode) == Some(DropMode::Models) {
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
        if !self.has_provider() {
            self.ai_notice(
                "no provider is set up yet — set one up first (Ctrl+P, then + add provider…)"
                    .to_string(),
            );
            return;
        }
        self.ai_open_dropdown(DropMode::Models);
    }

    /// Switch the active provider: record the
    /// choice through the management layer (A6g
    /// step 2 — the pick write and the removal-
    /// block lift it may carry are one management
    /// operation; the panel never touches the
    /// block records itself), re-resolve the
    /// config, and load its models (the dropdown
    /// stays open on the provider's row).
    ///
    /// The session-side selection stands whatever
    /// the write's outcome (the historical
    /// preference behaviour): a Pending write is
    /// retried on the poll path and its failure is
    /// announced if it never lands; a Failed write
    /// is announced at once. When no management
    /// paths exist the pick keeps the historical
    /// in-memory + preference-write path.
    /// The C1 scoped provider selection (§9.3): the
    /// write lands in the active profile file via
    /// gev-ai's `record_selection` (a provider switch
    /// clears the profile's model — C1.1), with the
    /// one shared-infra side effect the legacy path
    /// has: an explicit selection lifts the name's
    /// removal block, through the state transaction.
    /// The state slice's pick is NEVER written here.
    /// Returns false when the profile write could not
    /// be made (no profiles dir) so the caller can
    /// fall back to session-only behavior.
    fn ai_scoped_select(&mut self, name: &str, state_path: &std::path::Path) -> bool {
        let Some(dir) = Self::profiles_dir() else {
            return false;
        };
        let profile_name = self.ai.profile.name.clone();
        // E2: the profile write lands FIRST; the
        // block lift follows only on its success (the
        // reversed order left the block lifted when
        // the profile write failed, silently
        // unblocking a provider whose selection never
        // landed).
        if let Err(e) = gev_ai::profile::record_selection(&dir, &profile_name, name, None) {
            self.ai_notice(format!(
                "the selection of {name} for profile '{profile_name}' could not be saved: {e}"
            ));
            return true;
        }
        // The lift is computed from the slice INSIDE
        // the state transaction (E1), never from this
        // panel's earlier load.
        let name_owned = name.to_string();
        let lifted = match gev_ai::aistate::transact_state_with(
            state_path,
            &gev_ai::persist::TransactOpts::default(),
            |fresh| {
                let remaining: Vec<gev_ai::aistate::BlockedSelection> = fresh
                    .blocked
                    .iter()
                    .filter(|b| b.name != name_owned)
                    .cloned()
                    .collect();
                let lifted = remaining.len() != fresh.blocked.len();
                let ops = if lifted {
                    vec![gev_ai::aistate::AiStateOp::SetAiBlocked(remaining)]
                } else {
                    Vec::new()
                };
                Ok::<_, std::convert::Infallible>((ops, lifted))
            },
        ) {
            Ok((_, lifted)) => {
                if lifted {
                    self.ai_reload_state();
                }
                lifted
            }
            Err(e) => {
                let detail = match e {
                    gev_ai::aistate::StateTxError::Failed(e) => e.to_string(),
                    gev_ai::aistate::StateTxError::Aborted(never) => match never {},
                };
                // The selection DID land; only the
                // lift failed, so the provider remains
                // blocked — say exactly that, and
                // refresh so the panel shows the
                // blocked truth.
                self.ai_reresolve();
                self.ai_notice(format!(
                    "{name} selected for profile '{profile_name}', but the removal \
                     block against it could not be lifted: {detail} — it remains \
                     blocked until the lift succeeds; select it again to retry"
                ));
                return true;
            }
        };
        // Refresh the resolution through the one
        // path, so the installed config is the
        // resolver's result for the updated profile.
        self.ai_reresolve();
        if lifted {
            self.ai_notice(format!(
                "{name} selected for profile '{profile_name}' — its removal block is lifted"
            ));
        } else {
            self.ai_notice(format!(
                "{name} selected for profile '{profile_name}'"
            ));
        }
        true
    }

    /// The C1 scoped model pick, through the shared
    /// `record_model_pick` (E2/N2): a pick for the
    /// profile's own provider is written into the
    /// profile (provider+model together when the
    /// profile omits its provider); a pick for any
    /// other provider is session-only and announced
    /// as unsaved (a model is bound to its provider,
    /// C1.1 — it cannot be recorded against the
    /// profile's provider, and global state is never
    /// written under a named profile). Returns true
    /// when the pick was handled under the profile
    /// regime.
    fn ai_scoped_pick_model(&mut self, name: &str, id: &str) -> bool {
        if !self.ai_named_profile() {
            return false;
        }
        // E2/N2: the ONE shared model-pick persistence
        // operation decides the association from the
        // profile file's contents inside its locked
        // transaction — the panel's loaded copy of the
        // profile (the previous decision input) can be
        // stale against a concurrent provider switch.
        if let Some(dir) = Self::profiles_dir() {
            use gev_ai::profile::ModelPick;
            match gev_ai::profile::record_model_pick(&dir, &self.ai.profile.name, name, id) {
                Ok(ModelPick::ModelOnly) => {
                    self.ai_reresolve();
                    self.ai_notice(format!("model switched to {id} ({name})"));
                    return true;
                }
                Ok(ModelPick::ProviderAndModel) => {
                    self.ai_reresolve();
                    self.ai_notice(format!(
                        "model switched to {id} ({name}) — saved to profile '{}'",
                        self.ai.profile.name
                    ));
                    return true;
                }
                Ok(ModelPick::DifferentProvider { .. }) => {
                    // Session-only pick: fall through to
                    // the pending-override path below.
                }
                Err(e) => {
                    self.ai_notice(format!(
                        "the model choice could not be saved to profile '{}': {e}",
                        self.ai.profile.name
                    ));
                    return true;
                }
            }
        }
        {
            if let Some(provider) = self.ai.providers.get(self.ai.active_provider).cloned() {
                let mut cfg = ai::config_for(
                    &provider,
                    Some(id),
                    &self.ai.system_extra,
                    self.ai.context_policy,
                );
                cfg.profile_name = self.ai.profile.name.clone();
                // C2: a run-only pick rebuilds the
                // config from parts; the profile's
                // capabilities ride along, as its
                // name does — never a frontend switch.
                cfg.capabilities = self.ai.profile.capabilities;
                self.ai.session.set_config(cfg);
            }
            // The pick stands for the NEXT turn only:
            // the freshness gate reapplies it over the
            // adopted profile resolution and consumes
            // it, rather than the gate silently
            // reverting an announced switch (E1).
            self.ai.pending_override = Some((name.to_string(), Some(id.to_string())));
            self.ai_notice(format!(
                "model switched to {id} ({name}) for the next ask only — {name} is not profile '{}' provider, so nothing was saved",
                self.ai.profile.name
            ));
        }
        true
    }

    fn ai_switch_provider(&mut self, idx: usize) {
        if idx >= self.ai.providers.len() {
            return;
        }
        self.ai.active_provider = idx;
        let name = self.ai.providers[idx].name.clone();
        match self.manage_paths() {
            Some((ai_path, state_path)) if self.ai_named_profile() => {
                // C1 scoped write (§9.3): the selection
                // lands in the profile, never in the
                // state pick. The session-side selection
                // below stands on the panel's index, as
                // the legacy path's stands on its write.
                self.ai_scoped_select(&name, &state_path);
                let _ = ai_path;
            }
            Some((ai_path, state_path)) => {
                match gev_ai::manage::select_provider(&ai_path, &state_path, &name) {
                    gev_ai::manage::SelectOutcome::Landed {
                        lifted_block,
                        durability_uncertain,
                    } => {
                        self.ai_reload_state();
                        if lifted_block {
                            self.ai_notice(format!(
                                "{name} selected — its removal block is lifted"
                            ));
                        }
                        if durability_uncertain {
                            self.ai_notice(format!(
                                "the selection of {name} was saved — durability unconfirmed"
                            ));
                        }
                    }
                    gev_ai::manage::SelectOutcome::Pending { .. } => {
                        self.ai.pending_select = Some(PendingSelect {
                            name: name.clone(),
                            attempts: 0,
                        });
                        self.ai_notice(format!(
                            "selecting {name} — saving the choice is still unconfirmed; it will be retried"
                        ));
                    }
                    gev_ai::manage::SelectOutcome::Failed(failure) => {
                        self.ai_notice(format!(
                            "the selection of {name} could not be saved: {failure}"
                        ));
                    }
                }
            }
            None => {
                // Under a named profile there is no
                // global pick to write: the selection
                // stands on the panel's index alone.
                if !self.ai_named_profile() {
                    self.state_ai.provider = Some(name.clone());
                    self.persist_state();
                }
            }
        }
        // The explicit selection supersedes an
        // armed block on this name in the session,
        // whatever the write's outcome (the disk
        // lift is the management layer's, reported
        // above; a selection of a DIFFERENT name
        // disarms through ai_apply_provider's
        // moved-on rule, as before).
        if !self.ai_named_profile() {
            self.state_ai.provider = Some(name.clone());
        }
        if self
            .ai
            .selection_block
            .as_ref()
            .is_some_and(|b| b.provider_name == name)
        {
            self.ai.selection_block = None;
        }
        self.ai_apply_provider();
        // The provider-driven credential check
        // (A6g completion): selecting a stored
        // provider whose credential is absent opens
        // the masked key entry instead of fetching
        // models keylessly and noticing. Other
        // classes (store down, origin mismatch, an
        // Env offer) report inside the check and
        // the switch continues as before.
        if self.ai_maybe_prompt_credential(idx) {
            return;
        }
        self.ai_fetch_models();
        if let Some(d) = &mut self.ai.dropdown {
            if d.mode == DropMode::Providers {
                d.selected = idx;
            }
        }
        if let Some(cfg) = self.ai.session.config().cloned() {
            if cfg.wants_key() && self.ai_key_for(&cfg).is_none() {
                self.ai_notice(format!(
                    "{name}: key not set — {}",
                    key_setup_hint(&cfg)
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
        if self.ai_scoped_pick_model(&name, &id) {
            self.ai.dropdown = None;
            return;
        }
        self.state_ai.set_model(&name, &id);
        self.persist_state();
        self.ai_apply_provider();
        self.ai.dropdown = None;
        self.ai_notice(format!("model switched to {id} ({name})"));
    }

    /// Keys while the switcher dropdown is open: it
    /// owns them all. The dropdown is one of three
    /// lists (follow-up 4): Tab/→ moves provider →
    /// model, Tab/← moves back, Esc in the preset
    /// menu returns to the provider list (Esc
    /// elsewhere closes, as Ctrl+P does everywhere).
    /// The operation keys (Del, Ctrl+T) are
    /// provider-list operations; in the other lists
    /// they say so instead of acting on a provider
    /// the user is not looking at.
    fn handle_dropdown_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let mode = self.dropdown_mode();
        // The operation keys (A6g steps 3–4) run
        // first: they manage their own arm state.
        // Every other key disarms both armed
        // operations before it is handled.
        match key.code {
            KeyCode::Delete => {
                self.ai.test_arm = None;
                self.ai.test_arm_shown = None;
                if mode != DropMode::Providers {
                    self.ai_notice(
                        "provider operations live in the provider list — Tab switches lists"
                            .to_string(),
                    );
                } else if let Some(idx) = self.dropdown_target_provider() {
                    self.ai_remove_provider(idx);
                } else {
                    // No provider under the selected
                    // row (the "+ add provider…" row):
                    // say so instead of silently
                    // doing nothing (follow-up 3).
                    self.ai_notice("select a provider row to remove it".to_string());
                }
                return false;
            }
            KeyCode::Char('t' | 'T') if ctrl => {
                self.ai.remove_arm = None;
                self.ai.remove_arm_shown = None;
                if mode != DropMode::Providers {
                    self.ai_notice(
                        "provider operations live in the provider list — Tab switches lists"
                            .to_string(),
                    );
                } else if let Some(idx) = self.dropdown_target_provider() {
                    self.ai_test_connection(idx, "Ctrl+T");
                } else {
                    // No provider under the selected
                    // row (the "+ add provider…" row):
                    // say so instead of silently
                    // doing nothing (follow-up 3,
                    // manual feedback: "Ctrl+T does
                    // nothing").
                    self.ai_notice(
                        "select a provider row to test its connection".to_string(),
                    );
                }
                return false;
            }
            _ => {}
        }
        // Navigation does NOT disarm (follow-up 3):
        // arrowing to re-check the row an operation
        // is armed on must not cancel the
        // confirmation — with the old disarm-on-any-
        // key, Del → arrow → Del re-armed forever
        // and read as completely broken. List
        // switches (Tab/←/→) do not disarm either —
        // they are navigation in the same sense.
        // Every other key still disarms both arms.
        if !matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right
        ) {
            self.ai.remove_arm = None;
            self.ai.remove_arm_shown = None;
            self.ai.test_arm = None;
            self.ai.test_arm_shown = None;
        }
        match key.code {
            KeyCode::Esc => {
                if mode == DropMode::Presets {
                    // The preset menu is a submenu of
                    // the provider list: Esc steps
                    // back to it rather than closing.
                    self.ai_open_dropdown(DropMode::Providers);
                } else {
                    self.ai.dropdown = None;
                }
            }
            KeyCode::Char('p' | 'P') if ctrl => self.ai.dropdown = None,
            KeyCode::Tab | KeyCode::Right => {
                match mode {
                    DropMode::Providers => self.ai_switch_dropdown_mode(DropMode::Models),
                    DropMode::Models => self.ai_switch_dropdown_mode(DropMode::Providers),
                    DropMode::Presets => self.ai_switch_dropdown_mode(DropMode::Providers),
                }
            }
            KeyCode::BackTab | KeyCode::Left => {
                match mode {
                    DropMode::Models => self.ai_switch_dropdown_mode(DropMode::Providers),
                    DropMode::Providers => self.ai_switch_dropdown_mode(DropMode::Models),
                    DropMode::Presets => self.ai_switch_dropdown_mode(DropMode::Providers),
                }
            }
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
                    Some(item) => self.ai_dropdown_enter(item),
                    None => {}
                }
            }
            KeyCode::Backspace => {
                if mode == DropMode::Models {
                    if let Some(d) = &mut self.ai.dropdown {
                        d.filter.pop();
                    }
                    self.ai_dropdown_refilter_select();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                match mode {
                    DropMode::Models => {
                        if let Some(d) = &mut self.ai.dropdown {
                            d.filter.push(c);
                        }
                        self.ai_dropdown_refilter_select();
                    }
                    DropMode::Providers => {
                        // Typing in the provider list
                        // is a model search (the
                        // combined list's old
                        // behaviour): it switches to
                        // the model list with the
                        // typed filter.
                        if self.has_provider() {
                            self.ai_open_dropdown(DropMode::Models);
                            if let Some(d) = &mut self.ai.dropdown {
                                d.filter.push(c);
                            }
                            self.ai_dropdown_refilter_select();
                        }
                    }
                    DropMode::Presets => {}
                }
            }
            _ => {}
        }
        false
    }

    /// Open the manual model-entry prompt (the
    /// model list's "type a model name…" row;
    /// follow-up 4), prefilled with the current
    /// effective model so the common case is an
    /// edit, not a retype.
    fn ai_open_model_entry(&mut self) {
        let current = self
            .ai
            .session
            .config()
            .map(|c| c.model.clone())
            .unwrap_or_default();
        self.ai.dropdown = None;
        let cursor = current.chars().count();
        self.ai.model_entry = Some(ModelEntryForm {
            text: current,
            cursor,
        });
    }

    /// Confirm the manual model entry: the typed
    /// model is saved for the active provider
    /// through the same per-provider persistence a
    /// model pick uses (`state_ai.set_model` +
    /// `persist_state`). An empty entry is a
    /// notice, not a save — it would clear the
    /// provider's model silently.
    fn ai_model_entry_confirm(&mut self) {
        let Some(entry) = self.ai.model_entry.take() else {
            return;
        };
        let id = entry.text.trim().to_string();
        if id.is_empty() {
            self.ai_notice("no model was entered — nothing was saved".to_string());
            return;
        }
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let name = provider.name.clone();
        if self.ai_scoped_pick_model(&name, &id) {
            return;
        }
        self.state_ai.set_model(&name, &id);
        self.persist_state();
        self.ai_apply_provider();
        self.ai_notice(format!("model switched to {id} ({name})"));
    }

    /// Keys while the manual model-entry prompt is
    /// open: it owns them all (text editing, Enter
    /// confirms, Esc cancels).
    fn handle_model_entry_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.ai.model_entry = None,
            KeyCode::Enter => self.ai_model_entry_confirm(),
            KeyCode::Backspace => {
                if let Some(e) = &mut self.ai.model_entry {
                    if e.cursor > 0 {
                        let byte = e
                            .text
                            .char_indices()
                            .nth(e.cursor - 1)
                            .map(|(b, _)| b)
                            .unwrap_or(0);
                        e.text.remove(byte);
                        e.cursor -= 1;
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(e) = &mut self.ai.model_entry {
                    let byte = e
                        .text
                        .char_indices()
                        .nth(e.cursor)
                        .map(|(b, _)| b)
                        .unwrap_or(e.text.len());
                    if byte < e.text.len() {
                        e.text.remove(byte);
                    }
                }
            }
            KeyCode::Left => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = e.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if let Some(e) = &mut self.ai.model_entry {
                    let n = e.text.chars().count();
                    e.cursor = (e.cursor + 1).min(n);
                }
            }
            KeyCode::Home => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = e.text.chars().count();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(e) = &mut self.ai.model_entry {
                    let pos = e.cursor;
                    let byte = e
                        .text
                        .char_indices()
                        .nth(pos)
                        .map(|(b, _)| b)
                        .unwrap_or(e.text.len());
                    e.text.insert(byte, c);
                    e.cursor = pos + 1;
                }
            }
            _ => {}
        }
        false
    }

    /// Enter on a switcher-dropdown row — "open
    /// this row" (follow-up 3, manual feedback:
    /// edit belongs on Enter, not Ctrl+E). A
    /// provider row that is NOT active switches to
    /// it (the dropdown stays open, as a switch
    /// always has); a provider row that IS already
    /// active opens its edit form — so the setup
    /// flow is Enter (switch) → Enter again (edit).
    /// Model rows pick, the current-model row
    /// closes, the add row opens the add form, all
    /// as before. The mouse click dispatch shares
    /// this exact rule.
    fn ai_dropdown_enter(&mut self, item: DropItem) {
        match item {
            DropItem::Provider(i) => {
                // The one exception to "active
                // opens edit": while a selection
                // block is armed, the panel is
                // showing a blocked stand-in, and an
                // explicit Enter on ANY provider row
                // is the selection that lifts the
                // block (the A6d follow-up / A6f-3
                // carried rule) — whether the row is
                // the blocked provider itself or the
                // listed provider the user moves to.
                // It is a selection, not an edit.
                if i == self.ai.active_provider && self.ai.selection_block.is_none() {
                    // A Stored active provider whose
                    // credential is absent gets its
                    // automatic key prompt first (the
                    // provider-driven rule — this is
                    // the §3 re-select flow); every
                    // other case (key present, Env
                    // offer reported, None) falls
                    // through to the edit form.
                    if !self.ai_maybe_prompt_credential(i) {
                        self.ai_open_edit_form(i);
                    }
                } else {
                    self.ai_switch_provider(i);
                }
            }
            DropItem::AddProvider => {
                // The add row opens the preset menu
                // (follow-up 4), not a form.
                self.ai_open_dropdown(DropMode::Presets);
            }
            DropItem::Preset(i) => self.ai_add_preset(i),
            DropItem::CustomAdd => self.ai_open_add_form(),
            DropItem::ReplaceKey => {
                let idx = self.ai.active_provider;
                self.ai_open_credential_form_inner(idx, false);
            }
            DropItem::Model(i) => self.ai_pick_model(i),
            DropItem::CurrentModel => self.ai.dropdown = None,
            DropItem::ManualModel => self.ai_open_model_entry(),
        }
    }

    /// A plain click on a switcher-dropdown row
    /// (follow-up 3): the mouse twin of Enter on
    /// that row — it routes through the same
    /// `ai_dropdown_enter` dispatch, so a click on
    /// an inactive provider switches (and the
    /// provider-driven credential prompt still
    /// fires) and a click on the active provider
    /// opens its edit form. Armed operations are
    /// disarmed first, exactly as a non-operation
    /// keypress in the dropdown disarms them.
    pub(super) fn ai_dropdown_click(&mut self, item: DropItem) {
        self.ai.remove_arm = None;
        self.ai.remove_arm_shown = None;
        self.ai.test_arm = None;
        self.ai.test_arm_shown = None;
        // Land the dropdown's selection on the
        // clicked row, as if the user had arrowed
        // to it before pressing Enter.
        if let Some(pos) = self.dropdown_items().iter().position(|i| *i == item) {
            if let Some(d) = &mut self.ai.dropdown {
                d.selected = pos;
            }
        }
        self.ai_dropdown_enter(item);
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

    /// The provider an operation key in the
    /// dropdown acts on: the selected row's
    /// provider, or — when a model row of the
    /// active provider is selected — the active
    /// provider (its models are what the row
    /// belongs to). The add row has no provider.
    fn dropdown_target_provider(&self) -> Option<usize> {
        let items = self.dropdown_items();
        let selected = self.ai.dropdown.as_ref().map(|d| d.selected)?;
        match items.get(selected).copied() {
            Some(DropItem::Provider(i)) => Some(i),
            Some(DropItem::Model(_))
            | Some(DropItem::CurrentModel)
            | Some(DropItem::ReplaceKey) => Some(self.ai.active_provider),
            _ => None,
        }
    }

    /// The panel's inner width at the current
    /// terminal size, or the last drawn width when
    /// the size was never initialized; `None` when
    /// neither is known (before any draw in a test
    /// harness — the real app seeds `term_size` at
    /// startup).
    fn ai_panel_width(&self) -> Option<usize> {
        if self.term_size.0 > 0 {
            Some(
                (self.term_size.0 as usize)
                    .saturating_sub(if self.framed() { 2 } else { 0 }),
            )
        } else {
            self.ai.rect.map(|rect| rect.width as usize)
        }
    }

    /// Drain the in-flight request's events (called on
    /// every event-loop iteration and poll timeout).
    /// The drain itself — event consumption, stream
    /// accumulation, the finish logic, NEED fetches,
    /// the cap redispatch, history and logging — is
    /// the session's; the panel hands it the current
    /// document and applies the returned outcomes to
    /// the transcript, in order.
    pub fn poll_ai_events(&mut self) {
        self.poll_ai_models();
        self.poll_pending_select();
        self.poll_ai_test();
        // The host document for a possible NEED fetch,
        // built from the live fields by path — not via
        // `active_sections()`, whose whole-`self`
        // borrow would collide with the session's
        // mutable borrow for the call's duration. The
        // match mirrors `active_sections()` exactly.
        let doc = PanelDocument {
            lines: &self.lines,
            sections: match self.view {
                super::ViewKind::Structure => &self.outline.sections,
                super::ViewKind::Comments => match &self.comments {
                    Some(data) => &data.sections,
                    None => &self.outline.sections,
                },
            },
        };
        let outcomes = self.ai.session.poll(&doc);
        for outcome in outcomes {
            self.ai_apply_outcome(outcome);
        }
    }

    /// Apply one session outcome to the transcript.
    /// Pure entry effects, transcribed from the old
    /// per-event arms: the session has already made
    /// every decision (NEED, cap, history, logging) —
    /// nothing here parses a reply or chooses a fetch.
    fn ai_apply_outcome(&mut self, outcome: ai::Outcome) {
        // The shared disposition sink sees every
        // outcome first (PG1): the Final arm below
        // takes its proposal text from the sink's
        // committed answer.
        self.ai.answer_sink.apply(&outcome);
        match outcome {
            ai::Outcome::ReasoningDelta(s) => {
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
            }
            ai::Outcome::AnswerDelta(s) => {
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
            }
            ai::Outcome::AnswerCompleted { usage, disposition } => {
                self.ai_collapse_thinking();
                self.ai.thinking_entry = None;
                let aidx = self.ai.answer_entry.take();
                match disposition {
                    // The reply was a fetch request, not
                    // an answer: drop its entry.
                    ai::AnswerDisposition::DiscardedNeed => {
                        if let Some(i) = aidx {
                            self.ai.entries.remove(i);
                        }
                    }
                    // A committed final answer: the one
                    // disposition an A8i proposal can be
                    // extracted from.
                    ai::AnswerDisposition::Final => {
                        if let Some(i) = aidx {
                            if let Some(AiEntry::Answer { usage: u, .. }) =
                                self.ai.entries.get_mut(i)
                            {
                                *u = usage;
                            }
                        }
                        self.ai_note_proposal();
                    }
                    _ => {
                        if let Some(i) = aidx {
                            if let Some(AiEntry::Answer { usage: u, .. }) =
                                self.ai.entries.get_mut(i)
                            {
                                *u = usage;
                            }
                        }
                    }
                }
            }
            ai::Outcome::Fetched { label, line_count } => {
                let notice = if line_count > 0 {
                    format!("fetching {} · +{} lines", label, line_count)
                } else {
                    format!("fetching {} · nothing found", label)
                };
                self.ai.entries.push(AiEntry::Notice(notice));
                self.ai.follow = true;
            }
            ai::Outcome::Notice(text) => {
                self.ai_collapse_thinking();
                self.ai.entries.push(AiEntry::Notice(text));
                self.ai.thinking_entry = None;
                self.ai.answer_entry = None;
            }
            ai::Outcome::Disconnected => {
                // Collapse and notice, and reset the
                // entry indices like every other
                // terminal arm (Notice, completion,
                // error, cancel). Leaving them set was
                // the stale-index defect: the next
                // send's deltas resolved the dead turn's
                // indices and appended to its entries
                // instead of starting fresh ones.
                self.ai_collapse_thinking();
                self.ai.entries.push(AiEntry::Notice(
                    "error — the request ended unexpectedly".to_string(),
                ));
                self.ai.thinking_entry = None;
                self.ai.answer_entry = None;
            }
            ai::Outcome::TurnEnded => {}
        }
    }

    /// Cancel the in-flight request (Esc while
    /// streaming): the session claims the request's
    /// log end from its own accumulators, closes the
    /// turn, stops the request and applies the history
    /// rules — the partial answer stays as the
    /// assistant's message; with no answer text yet,
    /// the pending question leaves history instead, so
    /// the wire record stays well-formed. What remains
    /// here is the transcript's half: collapse the
    /// thinking block, and mark the answer entry
    /// cancelled when the request had produced one —
    /// or, when it never did, note the cancellation.
    fn ai_cancel(&mut self) {
        let report = self.ai.session.cancel();
        self.ai_collapse_thinking();
        self.ai.thinking_entry = None;
        let aidx = self.ai.answer_entry.take();
        if report.answer_had_text {
            if let Some(i) = aidx {
                if let Some(AiEntry::Answer { cancelled, .. }) =
                    self.ai.entries.get_mut(i)
                {
                    *cancelled = true;
                }
            }
        } else if aidx.is_none() {
            self.ai.entries
                .push(AiEntry::Notice("cancelled".to_string()));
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
    pub(super) fn ai_toggle_thinking(&mut self, entry: usize) {
        if let Some(AiEntry::Thinking { expanded, .. }) = self.ai.entries.get_mut(entry) {
            *expanded = !*expanded;
        }
    }

    /// Scroll the transcript by `delta` lines (keys and
    /// wheel share it): scrolling up sticks where it
    /// lands; reaching the bottom re-arms follow mode.
    pub(super) fn ai_scroll(&mut self, delta: i32) {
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
    pub(super) fn ai_insert(&mut self, c: char) {
        let mut chars: Vec<char> = self.ai.input.chars().collect();
        let at = self.ai.input_cursor.min(chars.len());
        chars.insert(at, c);
        self.ai.input = chars.into_iter().collect();
        self.ai.input_cursor = at + 1;
        // An edit refreshes the command suggestions
        // and re-arms a dismissed command mode (C3.1).
        self.ai.cmd_selected = 0;
        self.ai.cmd_dismissed = false;
        self.ai.cmd_notice = None;
        self.ai.cmd_navigated = false;
        self.ai.cmd_completed = false;
        self.ai.session.note_input_edited();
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
        // As in `ai_insert`: an edit refreshes the
        // command suggestions and re-arms command
        // mode (C3.1).
        self.ai.cmd_selected = 0;
        self.ai.cmd_dismissed = false;
        self.ai.cmd_notice = None;
        self.ai.cmd_navigated = false;
        self.ai.cmd_completed = false;
        self.ai.session.note_input_edited();
        true
    }

    /// The panel owns the keys while it is open: text
    /// edits the input, ↑/↓ and PgUp/PgDn scroll the
    /// transcript, Enter sends (or, on an empty input,
    /// toggles the last thinking block), Esc cancels a
    /// stream or closes the panel.
    pub(super) fn handle_ai_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // The switcher dropdown and the add-provider
        // form own the keys while either is open.
        if self.ai.dropdown.is_some() {
            return self.handle_dropdown_key(key);
        }
        if self.ai.credential_form.is_some() {
            return self.handle_credential_form_key(key);
        }
        if self.ai.model_entry.is_some() {
            return self.handle_model_entry_key(key);
        }
        if self.ai.form.is_some() {
            return self.handle_form_key(key);
        }
        // The inline settings view (C3.2) owns the
        // keys while open — after the dropdown and
        // the forms, which open OVER it (Enter on
        // the provider/model rows) and hand the keys
        // back when they close. One active input
        // owner at a time.
        if self.ai.settings.is_some() {
            let prompt_edit = self
                .ai
                .settings
                .as_ref()
                .map(|s| s.prompt_edit)
                .unwrap_or(false);
            if !prompt_edit {
                self.handle_settings_key(key);
                return false;
            }
            // Prompt editing: the chat input is the
            // editor. Enter commits and Esc cancels
            // here; every other key falls through to
            // the ordinary text-editing path below
            // (command mode is gated off while the
            // edit is active — see `cmd_suggestions`).
            match key.code {
                KeyCode::Enter => {
                    self.settings_commit_prompt_edit();
                    return false;
                }
                KeyCode::Esc => {
                    self.settings_cancel_prompt_edit();
                    return false;
                }
                _ => {}
            }
        }
        // Ordinary panel shortcuts resolve through the shared
        // keybinding registry (C3.3A); modal controls and input
        // text editing stay fixed in their existing handlers.
        let resolved = self
            .keybindings
            .resolve_key_event(keybindings::Context::AskPanel, key);
        // The Ctrl+T charge-confirmation lifecycle
        // is handled BEFORE any command-specific
        // interception (C3.1 E1/B2): a pending
        // connection-test arm is disarmed by any
        // key other than the test key itself and the
        // scrolling keys (the panel's existing
        // exemption, the keys a user presses to
        // read the disclosure) — so the command
        // paths below, several of which return
        // early, cannot leave an arm live behind
        // them, and no branch has to duplicate
        // the disarm. The exemption follows the
        // resolved actions, not raw key codes.
        let test_key = resolved == Some(keybindings::ActionId::AskTestConnection);
        let scroll_key = matches!(
            resolved,
            Some(keybindings::ActionId::AskScrollUp)
                | Some(keybindings::ActionId::AskScrollDown)
                | Some(keybindings::ActionId::AskPageUp)
                | Some(keybindings::ActionId::AskPageDown)
        );
        if !test_key && !scroll_key {
            self.ai.test_arm = None;
            self.ai.test_arm_shown = None;
        }
        // Local slash commands (C3.1): while the
        // suggestions are visible they own the
        // navigation and completion keys, and Esc
        // dismisses them (input and conversation
        // untouched — a second Esc, with the
        // suggestions already hidden, keeps its
        // usual meaning below). Enter on any
        // command-shaped, undismissed input resolves
        // locally and never falls through to a send;
        // with command mode dismissed, Enter takes
        // the ordinary path and sends the text
        // literally.
        if self.cmd_suggestions().is_some() {
            match key.code {
                KeyCode::Up => {
                    self.ai.cmd_selected = self.ai.cmd_selected.saturating_sub(1);
                    // Explicit selection through
                    // navigation (E1 destructive
                    // ruling): the keypress counts
                    // even where the highlight
                    // clamps at the end it started
                    // from.
                    self.ai.cmd_navigated = true;
                    return false;
                }
                KeyCode::Down => {
                    let len = self.cmd_suggestions().map(|h| h.len()).unwrap_or(0);
                    self.ai.cmd_selected =
                        (self.ai.cmd_selected + 1).min(len.saturating_sub(1));
                    self.ai.cmd_navigated = true;
                    return false;
                }
                KeyCode::Tab => {
                    if let Some(spec) = self.cmd_highlighted() {
                        self.ai.input = spec.path.to_string();
                        self.ai.input_cursor = self.ai.input.chars().count();
                        self.ai.cmd_selected = 0;
                        // Canonical completion (E1
                        // destructive ruling), and
                        // any showing refusal is
                        // stale for the completed
                        // text.
                        self.ai.cmd_completed = true;
                        self.ai.cmd_notice = None;
                    }
                    return false;
                }
                KeyCode::Esc => {
                    self.ai.cmd_dismissed = true;
                    // The transcript — refusal
                    // notices included — is visible
                    // again once the suggestions
                    // hide (E1/B4).
                    self.ai.cmd_notice = None;
                    return false;
                }
                _ => {}
            }
        }
        if key.code == KeyCode::Enter && self.cmd_shaped() && !self.ai.cmd_dismissed {
            // `ai_execute_command` owns the streaming
            // gate: while a request is streaming the
            // command does not execute — a local
            // notice names the restriction and the
            // input is kept.
            self.ai_command_enter();
            return false;
        }
        // Ctrl+T with the panel open but no switcher
        // (follow-up 3, manual feedback: the key did
        // nothing outside the dropdown): it tests
        // the ACTIVE provider through the same
        // two-press arm + disclosure as the dropdown
        // path. Any other key disarms a pending arm
        // — except scrolling, which the user may do
        // precisely to read the disclosure — exactly
        // as the dropdown's navigation keys do not
        // disarm there.
        if resolved == Some(keybindings::ActionId::AskTestConnection) {
            let idx = self.ai.active_provider;
            let key_label = self
                .keybindings
                .primary_display(keybindings::ActionId::AskTestConnection)
                .unwrap_or_else(|| "Ctrl+T".to_string());
            self.ai_test_connection(idx, &key_label);
            return false;
        }
        if !scroll_key {
            self.ai.test_arm = None;
            self.ai.test_arm_shown = None;
        }
        if let Some(action) = resolved {
            match action {
                keybindings::ActionId::AskToggleProvider => self.ai_toggle_dropdown(),
                keybindings::ActionId::AskClose => {
                    if self.ai.streaming() {
                        self.ai_cancel();
                    } else {
                        // Closing the panel discards a
                        // pending proposal with it (the
                        // answer stays in the transcript
                        // for the next open; the offer
                        // does not survive).
                        self.ai.proposal = None;
                        self.ai.open = false;
                    }
                }
                keybindings::ActionId::AskScrollUp => self.ai_scroll(-1),
                keybindings::ActionId::AskScrollDown => self.ai_scroll(1),
                keybindings::ActionId::AskPageUp => {
                    self.ai_scroll(-(self.ai.last_visible as i32))
                }
                keybindings::ActionId::AskPageDown => {
                    self.ai_scroll(self.ai.last_visible as i32)
                }
                _ => {}
            }
            return false;
        }
        match key.code {
            KeyCode::Enter => {
                if self.ai.streaming() {
                    // Enter is inert mid-stream.
                } else if self.ai.input.trim().is_empty() && self.ai.proposal.is_some() {
                    // A8i: a pending proposal owns
                    // Enter on an empty input — it
                    // lands the draft instead of
                    // sending or toggling thinking.
                    self.ai_apply_draft();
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
                    for (i, seg) in render::wrap_text(q, text_w).into_iter().enumerate() {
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
                        for seg in render::wrap_text(text, text_w) {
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
                    for seg in render::wrap_text(text, width.max(1)) {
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
                    for seg in render::wrap_text(s, text_w) {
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
            let wrapped = render::wrap_line(&remaining, text_w);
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
    /// Test-only convenience wrapper (production
    /// rendering uses `ai_dropdown_lines_and_hits`
    /// directly, for the click hits).
    #[cfg(test)]
    pub(super) fn ai_dropdown_lines(&self, ui: &crate::theme::UiTheme) -> Vec<Line<'static>> {
        self.ai_dropdown_lines_and_hits(ui).0
    }

    /// The dropdown's rendered lines plus its click
    /// hits: (line offset within the returned lines,
    /// dropdown item) for every selectable row —
    /// header and status lines carry no hit
    /// (follow-up 3).
    fn ai_dropdown_lines_and_hits(
        &self,
        ui: &crate::theme::UiTheme,
    ) -> (Vec<Line<'static>>, Vec<(usize, DropItem)>) {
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
        let mode = self.dropdown_mode();
        let mut header = match mode {
            DropMode::Providers => {
                format!(" providers · Enter open · Del remove · ^T test · Tab → models")
            }
            DropMode::Models => format!(" models for {active_name} · Tab → providers"),
            DropMode::Presets => {
                " add provider — pick a preset (its name + endpoint are handled for you), or Custom…"
                    .to_string()
            }
        };
        if mode == DropMode::Models && !filter.is_empty() {
            header.push_str(&format!(" · filter: {filter}"));
        }
        let mut rows: Vec<(Option<usize>, Line<'static>)> =
            vec![(None, Line::from(Span::styled(header, muted)))];
        // An armed operation shows ITSELF here
        // (follow-up 3, manual feedback: the arm
        // notice alone lands in the transcript
        // behind the dropdown, so a two-press
        // operation read as doing nothing). The
        // removal arm and the connection-test arm
        // are mutually exclusive.
        let arm_style = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        // The arm lines are wrapped at the panel
        // width (E2 blocker): a single unwrapped
        // row truncates mid-clause at any ordinary
        // width, the charge wording included. With
        // no known width (a direct call before any
        // draw) the line stays whole, as before.
        let arm_width = self.ai_panel_width();
        let push_arm = |rows: &mut Vec<(Option<usize>, Line<'static>)>, text: String| {
            match arm_width {
                Some(w) => {
                    for seg in render::wrap_text(&text, w.max(1)) {
                        rows.push((None, Line::from(Span::styled(seg, arm_style))));
                    }
                }
                None => rows.push((None, Line::from(Span::styled(text, arm_style)))),
            }
        };
        if let Some(name) = &self.ai.remove_arm {
            push_arm(
                &mut rows,
                format!(" press Del again to remove {name} — this cannot be undone"),
            );
        } else if let Some(name) = &self.ai.test_arm {
            let key_label = self.test_arm_key_label();
            push_arm(&mut rows, test_arm_pinned(&key_label, name));
        }
        // Header + arm lines are pinned above the
        // windowed list rows below (E2 blocker).
        let pinned_rows = rows.len();
        let mut status_shown = false;
        for (item_idx, item) in items.iter().enumerate() {
            if matches!(
                item,
                DropItem::Model(_) | DropItem::CurrentModel | DropItem::ManualModel
            ) && !status_shown
            {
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
                    if p.wants_key() && self.ai_provider_key_for(p).is_none() {
                        t.push_str(" · key not set");
                    }
                    t
                }
                DropItem::AddProvider => " + add provider…".to_string(),
                DropItem::ReplaceKey => format!(" replace key — {active_name}"),
                DropItem::Model(i) => {
                    let mut t = String::new();
                    if let Some(m) = self.ai_models_ok().and_then(|list| list.get(*i)) {
                        t = format!(" {}", m.id);
                        // The shared gev-ai annotation
                        // (A8e follow-up 3): the same
                        // string the CLI picker renders,
                        // so the two hosts cannot drift.
                        // A model with nothing reported
                        // renders exactly as before.
                        if let Some(ann) = m.capability_annotation() {
                            t.push_str(&format!(" · {ann}"));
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
                        .session
                        .config()
                        .map(|c| c.model.clone())
                        .unwrap_or_default();
                    format!(" {cur} (current)")
                }
                DropItem::Preset(i) => {
                    let preset = &PROVIDER_PRESETS[*i];
                    format!(" {} — {}", preset.name, preset.base_url)
                }
                DropItem::CustomAdd => {
                    " Custom… — your own name + endpoint".to_string()
                }
                DropItem::ManualModel => " type a model name…".to_string(),
            };
            rows.push((Some(item_idx), Line::from(Span::styled(text, style))));
        }
        if !status_shown && mode == DropMode::Models {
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
        // Window the list rows around the selected
        // row, with the header and any arm lines
        // PINNED above the window (E2 blocker):
        // feedback the windowing scrolls past is
        // feedback the user never sees, and a
        // two-press operation's disclosure must
        // survive navigation exactly as it does in
        // the command suggestions.
        let visible = self.ai.last_visible.max(1);
        let pinned_shown = pinned_rows.min(visible);
        let body_visible = visible - pinned_shown;
        let split = pinned_rows.min(rows.len());
        let (pinned, body) = rows.split_at(split);
        let mut windowed: Vec<(Option<usize>, Line<'static>)> =
            pinned.iter().take(pinned_shown).cloned().collect();
        if body_visible > 0 {
            let total = body.len();
            let start = if total <= body_visible {
                0
            } else {
                let sel_row = body
                    .iter()
                    .position(|(idx, _)| *idx == Some(selected))
                    .unwrap_or(0);
                sel_row
                    .saturating_sub(body_visible - 1)
                    .min(total.saturating_sub(body_visible))
            };
            windowed.extend(body.iter().skip(start).take(body_visible).cloned());
        }
        let hits: Vec<(usize, DropItem)> = windowed
            .iter()
            .enumerate()
            .filter_map(|(off, (idx, _))| idx.map(|i| (off, items[i])))
            .collect();
        let lines = windowed.into_iter().map(|(_, line)| line).collect();
        (lines, hits)
    }

    /// Render the manual model-entry prompt into
    /// the panel's inner rect (follow-up 4): one
    /// text field for a model id, used when the
    /// endpoint's discovery failed or offered
    /// nothing. Returns the text cursor position.
    fn render_model_entry(
        &self,
        frame: &mut Frame,
        inner: Rect,
        ui: &crate::theme::UiTheme,
    ) -> (u16, u16) {
        use unicode_width::UnicodeWidthChar as _;
        let entry = self.ai.model_entry.as_ref().expect("the prompt is open");
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        let provider = self
            .ai
            .providers
            .get(self.ai.active_provider)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let lines: Vec<Line<'static>> = vec![
            Line::from(Span::styled(
                format!(" model for {provider} — type a model name"),
                accent,
            )),
            Line::from(vec![
                Span::styled(" Model      : ".to_string(), accent),
                Span::raw(if entry.text.is_empty() {
                    "the model id, exactly as the provider names it".to_string()
                } else {
                    entry.text.clone()
                }),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Enter save this model · Esc cancel — discovery could not supply a list, so the name is typed instead of picked",
                muted,
            )),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
        let before: usize = entry
            .text
            .chars()
            .take(entry.cursor)
            .map(|c| c.width().unwrap_or(0))
            .sum();
        (
            (inner.x + 14 + before as u16).min(inner.x + inner.width.saturating_sub(1)),
            (inner.y + 1).min(inner.y + inner.height.saturating_sub(1)),
        )
    }

    pub(super) fn draw_ai_scrollbar(&self, frame: &mut Frame, style: Style) {
        let Some(inner) = self.ai.rect else {
            return;
        };
        let visible = self.ai.last_visible;
        let max = self.ai.last_total.saturating_sub(visible);
        if inner.width > 2
            && visible > 0
            && visible < inner.height as usize
            && max > 0
            && self.ai.dropdown.is_none()
            && self.ai.form.is_none()
            && self.ai.credential_form.is_none()
            && self.ai.model_entry.is_none()
        {
            let rect = Rect::new(inner.x, inner.y, inner.width, visible as u16);
            render::draw_scrollbar(frame, rect, max, self.ai.scroll, style);
        }
    }

    pub(super) fn render_ai_panel(&mut self, frame: &mut Frame, rect: Rect) -> Option<(u16, u16)> {
        let ui = self.theme.ui().clone();
        // The title is the provider/model chip
        // (follow-up 4): clicking its provider
        // segment opens the provider dropdown, its
        // model segment the model dropdown (Ctrl+P
        // opens the provider one). With no provider
        // set up, the model segment shows "-/-" —
        // there is nothing a model could belong to.
        let no_provider = !self.has_provider();
        let (provider_name, model_name, key_missing) = match self.ai.session.config() {
            Some(c) if !no_provider => (
                c.provider_name.clone(),
                if c.model.trim().is_empty() {
                    "(no model)".to_string()
                } else {
                    c.model.clone()
                },
                c.wants_key() && self.ai_key_for(c).is_none(),
            ),
            _ => ("no provider".to_string(), "-/-".to_string(), false),
        };
        // Record the segments' column spans for the
        // mouse hit test: the title is
        // " ask · <short-id> · <provider> · <model> …" on
        // the border row (rect.y), starting at rect.x.
        let short_id = short_session_id(self.ai.session.id());
        {
            let prefix_w = " ask · ".width() as u16;
            let id_w = short_id.width() as u16;
            let provider_start = rect.x + prefix_w + id_w + " · ".width() as u16;
            let provider_w = provider_name.width() as u16;
            let model_start = provider_start + provider_w + " · ".width() as u16;
            self.ai.chip_provider_span = Some((provider_start, provider_start + provider_w));
            self.ai.chip_model_span = Some((
                model_start,
                model_start + model_name.width() as u16,
            ));
        }
        // The native id leads the chrome so it stays visible
        // at narrow widths (and before any inference, logging
        // on or off); provider/model follow unchanged. The
        // current title (or, before the first accepted
        // question, the opened filename as a transient
        // presentation label — never stored as the title) is
        // appended only when the width leaves room for it.
        let mut title =
            format!(" ask · {short_id} · {provider_name} · {model_name}");
        if self.ai.streaming() {
            title.push_str(" · streaming — Esc cancels");
        } else if key_missing {
            title.push_str(" · key not set");
        }
        let display_title = self
            .ai
            .session
            .title()
            .map(str::to_string)
            .unwrap_or_else(|| self.ai_file_name());
        let sep_w = " · ".width();
        let room = (rect.width as usize).saturating_sub(title.width() + sep_w);
        if !display_title.is_empty() && room >= 4 {
            title.push_str(" · ");
            title.push_str(&render::truncate_middle(&display_title, room));
        }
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
            self.ai.dropdown_hits.clear();
            self.ai.form_hits.clear();
            return None;
        }
        // The add-provider form takes the whole panel.
        if self.ai.form.is_some() {
            self.ai.thinking_hits.clear();
            self.ai.dropdown_hits.clear();
            return Some(self.render_ai_form(frame, inner, &ui));
        }
        // So does the stored-credential form.
        if self.ai.credential_form.is_some() {
            self.ai.thinking_hits.clear();
            self.ai.dropdown_hits.clear();
            self.ai.form_hits.clear();
            return Some(self.render_credential_form(frame, inner, &ui));
        }
        // And the manual model-entry prompt
        // (follow-up 4).
        if self.ai.model_entry.is_some() {
            self.ai.thinking_hits.clear();
            self.ai.dropdown_hits.clear();
            self.ai.form_hits.clear();
            return Some(self.render_model_entry(frame, inner, &ui));
        }
        let width = inner.width as usize;
        let (input_lines, cursor_line, cursor_col) = self.ai_input_render(width);
        let input_h = input_lines.len() as u16;
        let preview = self.ai_preview();
        let preview_h = u16::from(!preview.is_empty());
        let transcript_h = inner.height.saturating_sub(preview_h + input_h);
        let mut all = self.ai_transcript_lines(width);
        let transcript_bar = width > 2
            && transcript_h > 0
            && all.len() > transcript_h as usize
            && self.ai.dropdown.is_none()
            && self.cmd_suggestions().is_none();
        if transcript_bar {
            all = self.ai_transcript_lines(width - 1);
        }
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
            self.ai.form_hits.clear();
            let (lines, hits) = self.ai_dropdown_lines_and_hits(&ui);
            // The hits land on the lines' terminal
            // rows, clamped to the transcript area
            // the lines render into (follow-up 3).
            self.ai.dropdown_hits = hits
                .into_iter()
                .filter(|(off, _)| (*off as u16) < transcript_h)
                .map(|(off, item)| (inner.y + off as u16, item))
                .collect();
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            self.note_disclosure_presentations(
                frame,
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            if preview_h > 0 {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        preview.clone(),
                        Style::default().fg(Color::DarkGray),
                    ))),
                    Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
                );
            }
            frame.render_widget(
                Paragraph::new(input_lines),
                Rect::new(inner.x, inner.y + transcript_h + preview_h, inner.width, input_h),
            );
            let cx = inner.x.saturating_add(cursor_col as u16);
            let cy = inner.y + transcript_h + preview_h + cursor_line as u16;
            return if cx < inner.x + inner.width && cy < inner.y + inner.height {
                Some((cx, cy))
            } else {
                None
            };
        }
        // The command suggestions (C3.1) replace the
        // transcript area while visible, the same way
        // the switcher dropdown does (the preview and
        // input lines below stay live).
        if self.cmd_suggestions().is_some() {
            self.ai.thinking_hits.clear();
            self.ai.form_hits.clear();
            let lines = self.ai_command_lines(&ui, width);
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            self.note_disclosure_presentations(
                frame,
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            if preview_h > 0 {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        preview.clone(),
                        Style::default().fg(Color::DarkGray),
                    ))),
                    Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
                );
            }
            frame.render_widget(
                Paragraph::new(input_lines),
                Rect::new(inner.x, inner.y + transcript_h + preview_h, inner.width, input_h),
            );
            let cx = inner.x.saturating_add(cursor_col as u16);
            let cy = inner.y + transcript_h + preview_h + cursor_line as u16;
            return if cx < inner.x + inner.width && cy < inner.y + inner.height {
                Some((cx, cy))
            } else {
                None
            };
        }
        // The inline settings view (C3.2) replaces
        // the transcript area while open, the same
        // way the dropdown and the suggestions do
        // (the preview and input lines below stay
        // live — the input is the prompt editor
        // while a prompt edit is active).
        if self.ai.settings.is_some() {
            self.ai.thinking_hits.clear();
            self.ai.form_hits.clear();
            let lines = self.ai_settings_lines(&ui, width);
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            self.note_disclosure_presentations(
                frame,
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            self.note_settings_presentation(
                frame,
                Rect::new(inner.x, inner.y, inner.width, transcript_h),
            );
            if preview_h > 0 {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        preview.clone(),
                        Style::default().fg(Color::DarkGray),
                    ))),
                    Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
                );
            }
            frame.render_widget(
                Paragraph::new(input_lines),
                Rect::new(inner.x, inner.y + transcript_h + preview_h, inner.width, input_h),
            );
            let cx = inner.x.saturating_add(cursor_col as u16);
            let cy = inner.y + transcript_h + preview_h + cursor_line as u16;
            return if cx < inner.x + inner.width && cy < inner.y + inner.height {
                Some((cx, cy))
            } else {
                None
            };
        }
        self.ai.dropdown_hits.clear();
        self.ai.form_hits.clear();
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
            Rect::new(
                inner.x,
                inner.y,
                inner.width - u16::from(transcript_bar),
                transcript_h,
            ),
        );
        self.note_disclosure_presentations(
            frame,
            Rect::new(
                inner.x,
                inner.y,
                inner.width - u16::from(transcript_bar),
                transcript_h,
            ),
        );
        if preview_h > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    preview.clone(),
                    Style::default().fg(Color::DarkGray),
                ))),
                Rect::new(inner.x, inner.y + transcript_h, inner.width, 1),
            );
        }
        frame.render_widget(
            Paragraph::new(input_lines),
            Rect::new(inner.x, inner.y + transcript_h + preview_h, inner.width, input_h),
        );
        let cx = inner.x.saturating_add(cursor_col as u16);
        let cy = inner.y + transcript_h + preview_h + cursor_line as u16;
        if cx < inner.x + inner.width && cy < inner.y + inner.height {
            Some((cx, cy))
        } else {
            None
        }
    }
}

/// The panel as the retrieval engine's host
/// document (A4): the model's current file —
/// its live lines and its active section tree —
/// offered through the engine's plain-data
/// interface. The engine resolves the NEED
/// forms; everything document-shaped stays
/// here: the tree traversal that flattens
/// sections into breadcrumb entries, and find
/// itself.
struct PanelDocument<'a> {
    lines: &'a [String],
    sections: &'a [Section],
}

impl ai::HostDocument for PanelDocument<'_> {
    fn source_lines(&self) -> &[String] {
        self.lines
    }

    fn section_entries(&self) -> Vec<ai::SectionEntry> {
        // All sections, by their breadcrumb path
        // (without the file name — the protocol's
        // spelling), in tree order.
        fn collect(
            sections: &[Section],
            trail: &mut Vec<String>,
            out: &mut Vec<ai::SectionEntry>,
        ) {
            for s in sections {
                trail.push(ai::section_title(s));
                out.push(ai::SectionEntry {
                    path: trail.join(" > "),
                    start_line: s.start_line,
                    end_line: s.end_line,
                });
                collect(&s.children, trail, out);
                trail.pop();
            }
        }
        let mut out = Vec::new();
        collect(self.sections, &mut Vec::new(), &mut out);
        out
    }

    fn find_match_lines(&self, term: &str) -> Vec<usize> {
        let line_refs: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        crate::find::find_all(&line_refs, term)
            .into_iter()
            .map(|m| m.line)
            .collect()
    }
}

mod config;
mod proposal;
mod providers;
mod settings;
mod slash;

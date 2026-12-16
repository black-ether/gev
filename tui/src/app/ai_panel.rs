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
pub(super) use self::config::PendingSelect;
pub(super) use self::providers::{CredentialForm, FormField, ProviderForm};
pub(super) use self::selectors::{AiDropdown, DropItem, ModelEntryForm};
pub(super) use self::settings::SettingsState;
#[cfg(test)]
pub(super) use self::selectors::DropMode;
#[cfg(test)]
pub(super) use self::settings::{SETTING_ROWS, SettingId};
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
mod selectors;
mod settings;
mod slash;

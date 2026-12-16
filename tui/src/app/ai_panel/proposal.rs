//! Edit proposals (A8i): the extraction of one complete
//! fenced block from a completed turn, its validation
//! against the turn's target and its application as a
//! draft. Split out of `ai_panel.rs`; the panel keeps its
//! state and coordination.

use super::*;

use super::context::section_at;

/// An A8i proposal: a completed turn's reply extracted
/// to exactly one complete fenced block (see
/// `extract_proposal`), held as panel state tied to
/// that turn — the selection target it answers, the
/// containing section it would land in, and the
/// replacement lines. Its life is short: on the
/// turn's completion it LANDS immediately as a draft
/// (auto-land, Amendment 4) unless the user is
/// already typing a follow-up in the input — then
/// it stays pending, and Enter on an emptied input
/// lands it instead. A new send supersedes it, and
/// closing the panel or resetting the conversation
/// discards it. It is never written anywhere else —
/// no file, no state key, no log beyond the research
/// log's ordinary turn record.
#[derive(Debug, Clone)]
pub(super) struct AiProposal {
    /// The selection target snapshot the turn was
    /// sent against (the conversation's target,
    /// cloned at completion).
    target: ai::Target,
    /// The containing section's index path — the
    /// draft's edit home resolves from it.
    container_path: Path,
    /// The extracted replacement lines (the block's
    /// content, split; endings are Policy B's to
    /// assign at the splice, never the model's).
    lines: Vec<String>,
}

/// The A8i edit protocol note (modeless, per the
/// plan's Amendment 2): appended to the first user
/// message of a conversation whose target is a
/// selection — the only send-side difference between
/// an ask and a potential edit. The wording is
/// conditional on purpose: an explanation ask against
/// the same selection is untouched by it, and a
/// rewrite ask is told the one shape whose reply can
/// land as a draft (see `extract_proposal`). The
/// system message is never touched — ask and edit
/// sends share it byte for byte.
pub(super) const EDIT_PROTOCOL_NOTE: &str = "\n\n[gev note: the user may ask you to rewrite the selected lines. If they do, reply with the complete replacement for the whole selection as exactly one fenced code block and nothing else — no prose before or after it, no explanation, no second block, no diff, and no line numbers. Emit the replacement in full, not a fragment.]";

/// The tag names that open a think block
/// (reasoning models wrap their chain-of-thought
/// in one of these before the actual reply).
pub(super) const THINK_TAG_NAMES: [&str; 2] = ["think", "thinking"];

/// Whether a think opening tag starts at byte `i` —
/// `<name` (ASCII case-insensitive, either name in
/// THINK_TAG_NAMES) followed by `>`, `/`, whitespace
/// or the end of the text — returning the name's
/// length when it does. A `<` starting a longer
/// lookalike name (`<thinkingoutloud>`) is not a tag.
pub(super) fn think_open_tag_at(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'<') || bytes.get(i + 1) == Some(&b'/') {
        return None;
    }
    let rest = &bytes[i + 1..];
    for name in THINK_TAG_NAMES {
        let name = name.as_bytes();
        if rest.len() >= name.len() && rest[..name.len()].eq_ignore_ascii_case(name) {
            match rest.get(name.len()) {
                None => return Some(name.len()),
                Some(&b) if b == b'>' || b == b'/' || b.is_ascii_whitespace() => {
                    return Some(name.len());
                }
                _ => {}
            }
        }
    }
    None
}

/// Find the end of the first think closing tag at
/// or after byte `from` — `</name`, optional
/// whitespace, then `>` — returning the index
/// just past that `>`. Either recognised name
/// closes a block: reasoning ends at the first
/// close tag, whatever spelling opened it.
pub(super) fn think_close_tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let rest = &bytes[i + 2..];
            for name in THINK_TAG_NAMES {
                let name = name.as_bytes();
                if rest.len() >= name.len() && rest[..name.len()].eq_ignore_ascii_case(name) {
                    let mut j = i + 2 + name.len();
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b'>') {
                        return Some(j + 1);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Remove every think block from the reply: a
/// paired block goes whole, fences and all; a tag
/// that never closes takes the rest of the reply
/// with it — a reply that opens a think block and
/// never leaves it is all reasoning and no answer.
/// A self-closing tag (`<think/>`) has no block
/// and only the tag goes. Hand-rolled scanning, no
/// regex: the rule stays small, deterministic and
/// auditable, in the codebase's style. Deliberately
/// naive in one recorded way (the cleaner is
/// defensive, not a parser): text whose literal
/// content contains a think tag loses everything
/// from that tag on, exactly as a fenced block
/// inside reasoning is lost with the block.
///
/// This is the editor's own copy of the CLI's
/// `-c` cleaner rule (A8h follow-up 4) — the same
/// deliberate small duplication the clipboard
/// encoder already has across the two hosts,
/// recorded as such, not a shared-crate refactor.
pub(super) fn strip_think_blocks(answer: &str) -> String {
    let bytes = answer.as_bytes();
    let mut out = String::with_capacity(answer.len());
    let mut segment = 0;
    let mut i = 0;
    while i < bytes.len() {
        if think_open_tag_at(bytes, i).is_some() {
            // The opening tag runs to its `>`; no
            // `>` at all means the tag itself is
            // the tail of the reply.
            let Some(gt) = bytes[i..].iter().position(|&b| b == b'>') else {
                out.push_str(&answer[segment..i]);
                return out;
            };
            let tag_end = i + gt + 1;
            out.push_str(&answer[segment..i]);
            if bytes[tag_end - 2] == b'/' {
                // Self-closing: nothing follows it
                // that belongs to a block.
                segment = tag_end;
                i = tag_end;
                continue;
            }
            match think_close_tag_end(bytes, tag_end) {
                Some(end) => {
                    segment = end;
                    i = end;
                }
                None => return out,
            }
        } else {
            i += 1;
        }
    }
    out.push_str(&answer[segment..]);
    out
}

/// The outcome of extracting an A8i proposal from
/// a completed turn's reply: the proposal itself,
/// or the reason there is none — split by whether
/// the panel should say so. Most non-proposals are
/// silent (the reply was just an answer); the two
/// retained structural failures are named, because
/// the user asked for an edit, the reply visibly
/// tried to carry one, and silence there reads as
/// gev ignoring the request (Jojo's live report,
/// 2026-12-09 — the A8i.1 offer fix).
pub(super) enum ProposalExtraction {
    /// Exactly one complete fenced block with
    /// non-whitespace content: its lines are the
    /// proposal.
    Lines(Vec<String>),
    /// No proposal, nothing said: no fenced block
    /// at all (a prose answer), or two or more
    /// complete blocks (gev never guesses which
    /// one is the replacement).
    Silent,
    /// A fence opened and never closed — the
    /// reply was cut off (or malformed) before
    /// its block completed. Named in the panel.
    CutOff,
    /// Exactly one complete fenced block whose
    /// content is all whitespace — the empty
    /// rule: an empty block is a model failing,
    /// not a deletion request. Named in the panel.
    EmptyBlock,
}

/// Extract the A8i proposal from a completed
/// turn's reply (the plan's §3.5 rule, as relaxed
/// by the A8i.1 offer fix — Amendment note in the
/// plan): strip think blocks first, then count
/// complete fenced blocks in what remains.
/// Exactly one, with real content, is the
/// proposal — REGARDLESS of prose elsewhere in
/// the reply. The original rule also demanded
/// whitespace-only outside the fence; Jojo's
/// first live use showed real models answer a
/// rewrite ask in chat shape (a lead-in line, the
/// block, a closing remark), and every such reply
/// silently stayed a chat answer — the feature
/// read as unable to tell a modification request
/// from a question. The relaxation is safe by
/// construction: the landing only ever inserts
/// the block's own lines into the buffer, so
/// prose around the block cannot become file
/// content — the strictness goal is preserved by
/// what the landing consumes, not by rejecting
/// the reply. Zero blocks, or two or more (gev
/// never guesses which block is the
/// replacement), extract to nothing, silently.
/// An unclosed fence and an empty block also
/// extract to nothing, but are named (see
/// `ProposalExtraction`).
///
/// The returned lines are the block's content
/// lines (`str::lines`: a trailing newline makes
/// no phantom final line, and a `\r\n` loses its
/// `\r` — the model does not get to smuggle
/// endings past Policy B, which assigns them at
/// the splice).
pub(super) fn extract_proposal(reply: &str) -> ProposalExtraction {
    let stripped = strip_think_blocks(reply);
    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in stripped.lines() {
        if line.trim_start().starts_with("```") {
            if in_fence {
                blocks.push(std::mem::take(&mut current));
                in_fence = false;
            } else {
                in_fence = true;
            }
        } else if in_fence {
            current.push(line.to_string());
        }
    }
    if in_fence {
        return ProposalExtraction::CutOff;
    }
    if blocks.len() != 1 {
        return ProposalExtraction::Silent;
    }
    let lines = blocks.pop().unwrap();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return ProposalExtraction::EmptyBlock;
    }
    ProposalExtraction::Lines(lines)
}

/// Whether a line is trivial for the span check
/// below: trimmed, it is empty or only closing
/// punctuation (`}`, `)`, `]`, `;`, `,`). Braces
/// and blank lines repeat legitimately at every
/// code seam, so they never carry a warning on
/// their own.
pub(super) fn span_line_is_trivial(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.chars().all(|c| matches!(c, '}' | ')' | ']' | ';' | ','))
}

/// The longest run of consecutive non-trivial
/// lines in `lines`.
pub(super) fn longest_nontrivial_run(lines: &[String]) -> usize {
    let mut best = 0;
    let mut run = 0;
    for line in lines {
        if span_line_is_trivial(line) {
            run = 0;
        } else {
            run += 1;
            best = best.max(run);
        }
    }
    best
}

/// The A8i span check (auto-land follow-up): does
/// a landed proposal look WIDER than the range it
/// replaced — the model answered for more lines
/// than were selected, so the block repeats lines
/// that already stand immediately outside the
/// range and the draft now holds them twice?
/// (Jojo's live shape: 2 lines selected, the
/// block covered ~8, its tail repeating the file
/// lines that follow the selection.) The rule is
/// deliberately conservative, so a same-span
/// replacement never trips it:
///
/// - an ALIGNED overlap: the block's tail equals
///   the file lines immediately FOLLOWING the
///   replaced range, in order, or the block's
///   head equals the file lines immediately
///   PRECEDING it — the largest such alignment
///   is the overlap; and
/// - the overlap contains a run of at least TWO
///   consecutive non-trivial lines (see
///   `span_line_is_trivial`): a single matched
///   line, or matched braces/blanks alone, is
///   not a warning.
///
/// The check never blocks or alters a landing —
/// it only words the draft's status, so a wide
/// reply is visible before Ctrl+S, not after.
pub(super) fn proposal_overlaps_neighbours(
    block_lines: &[String],
    file_lines: &[String],
    start_line: usize,
    end_line: usize,
) -> bool {
    // The replaced range is 1-based inclusive;
    // the neighbours are the file lines just
    // outside it (clamped — the ranges are
    // validated before the landing, the clamps
    // are belt-and-braces).
    let following = &file_lines[end_line.min(file_lines.len())..];
    let preceding =
        &file_lines[..start_line.saturating_sub(1).min(file_lines.len())];
    // Tail: the block's last k lines against the
    // first k following lines, largest k first.
    let mut k = block_lines.len().min(following.len());
    while k > 0 && block_lines[block_lines.len() - k..] != following[..k] {
        k -= 1;
    }
    if k > 0 && longest_nontrivial_run(&block_lines[block_lines.len() - k..]) >= 2 {
        return true;
    }
    // Head: the block's first k lines against the
    // last k preceding lines, largest k first.
    let mut k = block_lines.len().min(preceding.len());
    while k > 0 && block_lines[..k] != preceding[preceding.len() - k..] {
        k -= 1;
    }
    k > 0 && longest_nontrivial_run(&block_lines[..k]) >= 2
}

impl Model {
    /// The edit home of a selection's containing
    /// section: the section an A8i draft is built
    /// over, as (edit path, display depth). A display
    /// node compresses a wrapper chain into one row
    /// keyed by its head, and edit entry resolves a
    /// chain at its head (the chain head's buffer is
    /// the one the display numbers) — so when the
    /// container is a chain's rendered target, the
    /// home is the chain's head section, whose range
    /// covers the container's. A container no display
    /// node renders as head or target (an intermediate
    /// chain link) is its own home, at its tree depth.
    pub(super) fn ai_edit_home(&self, container: &Path) -> (Path, usize) {
        let mut stack: Vec<&Node> = self.nodes.iter().collect();
        while let Some(n) = stack.pop() {
            if n.head == *container || n.target == *container {
                return (n.head.clone(), n.depth);
            }
            stack.extend(n.children.iter());
        }
        (container.clone(), container.len())
    }

    /// The A8i send-time range-shape check (the
    /// plan's §2.2): the landing machinery is one
    /// edit buffer over one section's edit range, so
    /// a selection send is an edit candidate exactly
    /// when its snapshot is ONE contiguous block,
    /// inside ONE section (its edit home's range —
    /// the section plus its trailing blank gap).
    /// Anything else refuses BY NAME before any
    /// network use, so a refused shape never spends
    /// a request: multi-block, cross-section / gap /
    /// header-only (no container), and a block
    /// running outside its section's editable lines.
    /// Under the modeless design every selection
    /// send carries the protocol note, so the check
    /// gates the send itself, not a mode. Non-
    /// selection targets are untouched: section and
    /// gap asks proceed exactly as before.
    ///
    /// Comments view is deliberately NOT in this
    /// set: selection-ask there is shipped behaviour
    /// (the plan's §2.5 — and the PTY smoke pins a
    /// comments-view selection ask going out), so
    /// its sends proceed as asks; the edit refusal
    /// for a comments-view selection lives at the
    /// LANDING instead (`ai_apply_draft`), where a
    /// draft attempt refuses with edit entry's own
    /// wording. The §6 table's send-time row for
    /// comments view was written against the armed-
    /// mode design, where an edit send was a
    /// distinct thing; modeless, the landing is the
    /// first moment an edit is actually attempted.
    pub(super) fn ai_edit_shape_check(&self) -> Result<(), String> {
        let Some(t) = &self.ai.target else {
            return Ok(());
        };
        if !t.selection {
            return Ok(());
        }
        if self.view == crate::app::ViewKind::Comments {
            return Ok(());
        }
        if t.blocks.len() != 1 {
            return Err(format!(
                "sending refused — nothing was sent: the selection covers {} separate blocks, and rewriting a selection takes one continuous range of lines inside a single section",
                t.blocks.len()
            ));
        }
        let Some(container) = &self.ai.target_path else {
            return Err("sending refused — nothing was sent: the selection isn't inside a single section (it spans sections, or sits in the gap between them), and rewriting a selection takes lines inside one section".to_string());
        };
        let (home, _) = self.ai_edit_home(container);
        let Some(section) = section_at(self.active_sections(), &home) else {
            return Err("sending refused — nothing was sent: the selection's section no longer resolves, so it can't be rewritten — re-select and ask again".to_string());
        };
        let (start, end) = self.edit_range(section);
        let block = &t.blocks[0];
        if block.start_line < start || block.end_line > end {
            return Err("sending refused — nothing was sent: the selection runs outside its section's editable lines (the section itself and its trailing blank lines), and rewriting a selection takes lines inside one section".to_string());
        }
        Ok(())
    }

    /// A8i: a Final reply against a selection target
    /// becomes a draft when it extracts to exactly
    /// one complete fenced block (see
    /// `extract_proposal`). The proposal is assembled
    /// as panel state tied to the turn — the target
    /// snapshot, its containing section, the lines —
    /// and then, per Amendment 4 (auto-land), it
    /// LANDS immediately through `ai_apply_draft`
    /// when the panel input is empty: Jojo's live
    /// use showed the Enter-to-apply keypress read
    /// as the feature not working — he asked for a
    /// modification and expected it to happen. The
    /// safety boundary was never the keypress: a
    /// draft is an unsaved buffer, the disk changes
    /// only at Ctrl+S, Esc discards, Ctrl+Z
    /// reverses. The one guard: a NON-EMPTY input
    /// means the user is already typing a follow-up,
    /// and landing would yank them into the editor
    /// mid-thought — then the proposal stays pending
    /// behind the Enter-to-apply offer (announced
    /// once, here; the preview line carries it from
    /// then on), exactly as before auto-land. A
    /// reply with no block (or several) is just an
    /// answer (Amendment 2): nothing held, nothing
    /// landed. The two retained extraction failures
    /// — a block cut off mid-fence, an empty block —
    /// ARE named here (the A8i.1 offer fix): the
    /// user asked for an edit and the reply visibly
    /// tried to carry one, so silence would read
    /// as the request being ignored.
    pub(super) fn ai_note_proposal(&mut self) {
        let Some(target) = &self.ai.target else {
            return;
        };
        if !target.selection {
            return;
        }
        // The proposal text is the sink's committed
        // answer (PG1): the same string the CLI would
        // print for this turn, accumulated from the
        // same deltas the transcript entry shows.
        let Some(text) = self.ai.answer_sink.committed().map(str::to_string) else {
            return;
        };
        let lines = match extract_proposal(&text) {
            ProposalExtraction::Lines(lines) => lines,
            ProposalExtraction::Silent => return,
            ProposalExtraction::CutOff => {
                self.ai_notice(
                    "no draft — the reply's code block was cut off before it closed; ask again"
                        .to_string(),
                );
                return;
            }
            ProposalExtraction::EmptyBlock => {
                self.ai_notice(
                    "no draft — the reply's code block was empty".to_string(),
                );
                return;
            }
        };
        let Some(container_path) = self.ai.target_path.clone() else {
            return;
        };
        self.ai.proposal = Some(AiProposal {
            target: target.clone(),
            container_path,
            lines,
        });
        self.ai.follow = true;
        if self.ai.input.trim().is_empty() {
            // Auto-land (Amendment 4): the draft
            // lands NOW, on the completion. The
            // landing speaks for itself — the
            // AI-draft status on success, its named
            // refusal notice here in the panel
            // otherwise — so no offer is announced.
            self.ai_apply_draft();
        } else {
            // The one guard: the user is already
            // typing a follow-up — landing would
            // yank them out of the panel mid-thought.
            // The proposal stays pending behind the
            // Enter-to-apply offer, exactly as
            // before auto-land.
            self.ai_notice(
                "draft ready — Enter to review it in the editor · Esc closes and discards the proposal"
                    .to_string(),
            );
        }
    }

    /// A8i: land the pending proposal as a draft edit
    /// session. Two callers: the turn's completion
    /// itself (auto-land, Amendment 4 — the ordinary
    /// path), and Enter on an empty input for a
    /// proposal held pending because the user was
    /// typing at completion. The panel closes and the
    /// editor opens the containing section's edit
    /// buffer — built through the same `make_edit_state`
    /// as a hand-opened session — with the proposal
    /// spliced over the selected lines by
    /// `EditState::replace_lines`. From there
    /// everything is the ordinary editor: review and
    /// edit freely, Ctrl+S keeps it (hash guard and
    /// all), Esc discards it (nothing was ever
    /// written), Ctrl+Z undoes it — the model proposed
    /// text; only the user's own save keystroke ever
    /// writes the file.
    ///
    /// The landing re-validates before it splices
    /// (the plan's §5.3, layer 2): the snapshot's
    /// block source is compared against the live
    /// lines for the same range. The panel is modal,
    /// so the lines cannot have moved interactively —
    /// the check exists because it is one comparison
    /// at the exact seam where a future change (a
    /// non-modal panel, a background reload) would
    /// otherwise silently corrupt, and it is pinned by
    /// a seam-level test that mutates the lines. A
    /// mismatch refuses and drafts nothing. A proposal
    /// identical to the selected lines short-circuits
    /// beside it: drafting it would open a dirty
    /// session whose save rewrites the file for
    /// nothing. Either way the proposal is consumed —
    /// the answer stays in the transcript, and a
    /// fresh ask is the way to a fresh proposal.
    pub(super) fn ai_apply_draft(&mut self) {
        let Some(proposal) = self.ai.proposal.take() else {
            return;
        };
        if self.view == crate::app::ViewKind::Comments {
            self.ai_notice(
                "editing isn't available in comments view yet — the proposal was discarded"
                    .to_string(),
            );
            return;
        }
        if proposal.target.blocks.len() != 1 {
            self.ai_notice(
                "the proposal's selection no longer has a single editable range — nothing drafted; re-select and ask again"
                    .to_string(),
            );
            return;
        }
        let block = proposal.target.blocks[0].clone();
        if self.source_lines(block.start_line, block.end_line) != block.source {
            self.ai_notice(
                "the selected lines changed since the answer arrived — nothing drafted; re-select and ask again"
                    .to_string(),
            );
            return;
        }
        if proposal.lines.join("\n") == block.source {
            self.ai_notice(
                "the proposal matches the selected lines — nothing to draft".to_string(),
            );
            return;
        }
        let (home, depth) = self.ai_edit_home(&proposal.container_path);
        let state = {
            let Some(section) = section_at(self.active_sections(), &home) else {
                self.ai_notice(
                    "the selection's section no longer resolves — nothing drafted; re-select and ask again"
                        .to_string(),
                );
                return;
            };
            let (range_start, range_end) = self.edit_range(section);
            if block.start_line < range_start || block.end_line > range_end {
                self.ai_notice(
                    "the selection no longer sits inside its section's editable lines — nothing drafted; re-select and ask again"
                        .to_string(),
                );
                return;
            }
            let cursor_line = block.start_line - section.start_line;
            self.make_edit_state(home.clone(), section, depth, cursor_line)
        };
        let Some(mut state) = state else {
            self.ai_notice(
                "editing unavailable: this view has no file backing — nothing drafted"
                    .to_string(),
            );
            return;
        };
        let start_idx = block.start_line - state.start_line;
        let end_idx = block.end_line - state.start_line;
        state.replace_lines(start_idx, end_idx, &proposal.lines);
        // The span check (auto-land follow-up): a
        // block wider than the selection repeats
        // the lines standing beside the range, and
        // the draft now holds them twice — the
        // status below says so before Ctrl+S,
        // never after. Advisory only (see
        // `proposal_overlaps_neighbours` for the
        // exact rule); the landing stands either
        // way.
        let wider = proposal_overlaps_neighbours(
            &proposal.lines,
            &self.lines,
            block.start_line,
            block.end_line,
        );
        // Install the session exactly as edit entry
        // does — the live provider over the new
        // buffer, a fresh edit-scope search — with
        // the AI-draft status in place of the plain
        // edit hint, so the buffer's provenance is
        // never ambiguous.
        self.expanded.insert(home);
        self.live = make_live(
            &self.outline.lang,
            self.lines.clone(),
            self.highlights.as_ref(),
            state.start_line,
            state.orig_range,
        );
        self.edit = Some(state);
        self.search.edit_matches.clear();
        self.search.edit_current = None;
        self.search.edit_stale_since = None;
        self.search.edit_version = 0;
        self.clear_selection();
        self.ai.open = false;
        self.status = Some(if wider {
            "AI draft — review · Ctrl+S keeps it · Esc discards · the reply looks wider than the selection — check for duplicated lines"
                .to_string()
        } else {
            "AI draft — review · Ctrl+S keeps it · Esc discards".to_string()
        });
        self.rebuild();
        self.ensure_selected_visible();
    }
}

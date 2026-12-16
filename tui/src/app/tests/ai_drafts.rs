use super::super::ai_panel::AiEntry;
use super::*;
use crate::ai;
use crate::model::RowKind;
use std::sync::Arc;

/// The README's lines 40..51 shape, renumbered from 1:
/// a Markdown heading whose bullet paragraph the
/// producer splits into a `text` section (line 7..=8)
/// wrapping a single child (line 8) — a wrapper-link
/// chain whose display row is numbered by the HEAD's
/// start line (7), while the chain target starts at 8.
const MD_CHAIN_SRC: &str = "## gev — Glance, Edit, View\n\
    \n\
    `gev` is the companion terminal viewer for the same outlines. It\n\
    renders inline in your terminal — no full-screen takeover, and the\n\
    final frame stays in your scrollback when you quit.\n\
    \n\
    - **Glance** — the folded outline, foldable by mouse or arrow keys,\n\
    \x20 with syntax colour throughout.\n\
    - **Edit** — press Enter on any section to edit just that section;\n\
    \x20 Ctrl+S saves in place, byte-preserving outside the section.\n";

fn expanded_md_chain_model(tag: &str) -> (Model, std::path::PathBuf) {
    let (mut m, path) = temp_model_ext(tag, "md", MD_CHAIN_SRC);
    let mut stack: Vec<&Node> = m.nodes.iter().collect();
    let mut heads = Vec::new();
    while let Some(n) = stack.pop() {
        heads.push(n.head.clone());
        stack.extend(n.children.iter());
    }
    for h in heads {
        m.expanded.insert(h);
    }
    m.rebuild();
    (m, path)
}

/// The number a row displays: the leading integer of
/// its rendered text (the gutter line number).
fn displayed_line(row: &crate::model::Row) -> usize {
    let text = row.text.trim_start();
    let digits: String = text.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().expect("row displays a line number")
}

#[test]
fn enter_on_markdown_chain_head_row_lands_on_the_displayed_line() {
    let (mut m, path) = expanded_md_chain_model("mdchain-a");
    // The bullet paragraph's row: displayed as line 7,
    // describing both chain fragments.
    let row = m
        .rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if head.as_slice() == [0, 1]))
        .expect("the bullet paragraph renders a section row");
    assert_eq!(displayed_line(&m.rows[row]), 7);
    assert!(m.rows[row].text.contains("- **Glance**"));
    m.selected = row;
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter opens the edit buffer");
    // The buffer is the DISPLAYED section's range — the
    // head's lines 7..=8, both of them — and the cursor
    // sits on the displayed line, not the chain target's
    // first line (8).
    assert_eq!(edit.start_line, 7);
    assert_eq!(edit.orig_range, (7, 8));
    assert_eq!(edit.cursor_line, 0);
    assert_eq!(edit.lines.len(), 2);
    assert!(edit.lines[0].text.contains("- **Glance**"));
    assert!(edit.lines[1].text.contains("with syntax colour"));
    press(&mut m, KeyCode::Esc);
    assert!(m.edit.is_none(), "clean buffer: Esc leaves edit mode");

    // The chain target's own line as a body row of the
    // head: Enter lands on IT (line 8), in the same
    // head-range buffer.
    select_body(&mut m, 8);
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter opens the edit buffer");
    assert_eq!(edit.start_line + edit.cursor_line, 8);
    assert_eq!(edit.orig_range, (7, 8));
    press(&mut m, KeyCode::Esc);

    // Neighbours: the paragraph section above (displayed
    // 3) and the heading's blank body line (6) land on
    // their displayed lines too.
    let row3 = m
        .rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if head.as_slice() == [0, 0]))
        .expect("the paragraph renders a section row");
    assert_eq!(displayed_line(&m.rows[row3]), 3);
    m.selected = row3;
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter opens the edit buffer");
    assert_eq!(edit.start_line + edit.cursor_line, 3);
    press(&mut m, KeyCode::Esc);
    select_body(&mut m, 6);
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter opens the edit buffer");
    assert_eq!(edit.start_line + edit.cursor_line, 6);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn enter_lands_on_the_displayed_line_for_every_markdown_row() {
    let (mut m, path) = expanded_md_chain_model("mdchain-b");
    // Every enterable row of the expanded view: Enter's
    // landing line (buffer start + cursor) equals the
    // number the row displays.
    let enterable: Vec<usize> = m
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            matches!(
                r.kind,
                RowKind::Section { .. } | RowKind::Body { .. } | RowKind::RootLine { .. }
            )
        })
        .map(|(i, _)| i)
        .collect();
    assert!(enterable.len() >= 8, "the fixture renders a full table of rows");
    for i in enterable {
        let want = displayed_line(&m.rows[i]);
        m.selected = i;
        press(&mut m, KeyCode::Enter);
        let edit = m
            .edit
            .as_ref()
            .unwrap_or_else(|| panic!("Enter on row {i} opens the edit buffer"));
        assert_eq!(
            edit.start_line + edit.cursor_line,
            want,
            "row {i} displays {want} and must land on it"
        );
        press(&mut m, KeyCode::Esc);
        assert!(m.edit.is_none());
    }
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn enter_on_python_wrapper_chain_row_lands_on_the_displayed_line() {
    // The same defect class in a code file: a tier-1
    // synthetic `if` wrapper (head 1..=3) chained to the
    // `def` inside it (target 2..=3). The row displays
    // the head's line (1).
    let src = "if x:\n    def f():\n        pass\n";
    let (mut m, path) = temp_model_ext("pychain", "py", src);
    let row = m
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::Section { .. }))
        .expect("the wrapper renders a section row");
    assert_eq!(displayed_line(&m.rows[row]), 1);
    m.selected = row;
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter opens the edit buffer");
    assert_eq!(edit.start_line, 1);
    assert_eq!(edit.orig_range, (1, 3));
    assert_eq!(edit.cursor_line, 0);
    assert_eq!(edit.lines.len(), 3);
    press(&mut m, KeyCode::Esc);

    // Save-and-stay re-enters the same head range (the
    // save path resolves the section the same way as
    // entry): edit the `pass` line — a change that keeps
    // the outline's shape — save, still on lines 1..=3.
    m.selected = row;
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::End);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_s(&mut m);
    assert_eq!(m.status.as_deref(), Some("saved"));
    let edit = m.edit.as_ref().expect("save-and-stay keeps the buffer");
    assert_eq!(edit.start_line, 1);
    assert_eq!(edit.orig_range, (1, 3));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "if x:\n    def f():\n        passx\n"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

// ------------------------------------------------
// A8i.1: modeless selection editing — the protocol
// note on selection sends, strict extraction, the
// apply-as-draft landing, and the send-time
// range-shape refusals.
// ------------------------------------------------

/// Open the panel on `m` with the stub config and
/// the CURRENT outline selection as the target (the
/// A8i counterpart of `open_ai`, which targets the
/// cursor's section instead).
fn open_ai_on_selection(m: &mut Model, base_url: &str) {
    m.ai.session.set_config(ai_test_config(base_url));
    m.ai.providers = vec![ai::Provider {
        name: "stub".to_string(),
        base_url: base_url.to_string(),
        model: "stub/model".to_string(),
        api_key_env: String::new(),
        auth: ai::AuthMethod::None,
        credential: String::new(),
    }];
    m.ai.active_provider = 0;
    let (target, path) = m.selection_target().expect("a selection target");
    m.ai.target = Some(target);
    m.ai.target_path = path;
    m.ai.open = true;
}

/// Type `q` into the open panel and send it.
fn ai_ask(m: &mut Model, q: &str) {
    m.ai.input = q.to_string();
    m.ai.input_cursor = q.chars().count();
    press(m, KeyCode::Enter);
}

/// A two_root temp model with section a expanded and
/// its body lines 2–3 drag-selected, the panel open
/// on that selection against a stub serving
/// `responses`. Returns (model, file path, stub
/// bodies) — the shared A8i landing setup.
fn a8i_setup(
    name: &str,
    responses: Vec<String>,
) -> (Model, std::path::PathBuf, Arc<std::sync::Mutex<Vec<Vec<u8>>>>) {
    let (url, bodies) = ai_stub_recording(responses);
    let (mut m, path) = temp_model(name, TWO_ROOT_SRC);
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body 3,
    // 4 root 4, 5 b header.
    drag_rows(&mut m, 2, 3);
    open_ai_on_selection(&mut m, &url);
    (m, path, bodies)
}

#[test]
fn a8i_selection_send_carries_the_protocol_note_and_an_ask_does_not() {
    // The selection send: the first user message is
    // the ordinary context message PLUS the edit
    // protocol note; the system message is the ask's
    // own, byte for byte.
    let (mut m, path, bodies) = a8i_setup(
        "a8i-note",
        vec![ai_sse(&["They call x and close the function."])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    {
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1, "one request went out");
        let body: serde_json::Value = serde_json::from_slice(&seen[0]).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(
            messages[0]["content"].as_str().unwrap(),
            ai::system_content(&ai_test_config("http://unused")),
            "the system message is byte-identical to an ask's"
        );
        let first = messages[1]["content"].as_str().unwrap();
        assert!(first.contains("Target: selection, lines 2-3"), "{first}");
        assert!(first.contains("Question: Rewrite these lines."), "{first}");
        assert!(first.contains("[gev note:"), "{first}");
        assert!(
            first.contains("exactly one fenced code block"),
            "{first}"
        );
    }
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // The plain ask (a section target, no selection):
    // no note anywhere in the request.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Section answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    ai_ask(&mut m, "What does a do?");
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(seen.len(), 1);
    let text = String::from_utf8_lossy(&seen[0]).into_owned();
    assert!(
        !text.contains("[gev note:"),
        "a plain ask carries no protocol note: {text}"
    );
}

#[test]
fn a8i_fenced_reply_auto_lands_the_draft_and_splices_the_selection() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-land",
        vec![ai_sse(&["```rust\n    x();\n    z();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    // Auto-land (Amendment 4): the input was empty
    // at the completion, so there is no offer to
    // accept — no "draft ready" notice, no Enter.
    // The draft has ALREADY landed: the panel
    // closed into section a's edit buffer, the
    // proposal spliced over lines 2–3, dirty, with
    // the AI-draft status.
    assert!(
        !ai_notices(&m)
            .iter()
            .any(|n| n.starts_with("draft ready")),
        "auto-land announces no offer: {:?}",
        ai_notices(&m)
    );
    assert!(!m.ai.open, "the panel closed into the draft");
    assert_eq!(
        m.status.as_deref(),
        Some("AI draft — review · Ctrl+S keeps it · Esc discards")
    );
    let edit = m.edit.as_ref().expect("a draft edit session");
    assert_eq!(edit.path, vec![0]);
    assert_eq!(edit.orig_range, (1, 4));
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn a() {", "    x();", "    z();", "}", ""]);
    assert!(edit.dirty);
    // Nothing has touched the file: the draft is a
    // buffer, not a write.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_draft_save_writes_only_the_section_and_ctrl_z_reverses_it() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-save",
        vec![ai_sse(&["```rust\n    x();\n    z();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed at the completion");
    // Ctrl+S keeps it: the file's bytes change only
    // inside section a — asserted as whole-file
    // equality against the hand-computed result.
    press_ctrl_s(&mut m);
    let edited = "fn a() {\n    x();\n    z();\n}\n\nfn b() {\n    y();\n}\n";
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    // The undo checkpoint's integration pin for an
    // A8i edit: save-and-stay adopted the draft's
    // history, so Ctrl+Z steps back over the save
    // and the guarded write restores the original
    // bytes exactly.
    press_ctrl_z(&mut m);
    assert_eq!(m.status.as_deref(), Some("undone — saved"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_draft_discard_leaves_the_file_byte_identical() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-discard",
        vec![ai_sse(&["```rust\n    x();\n    z();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed at the completion");
    // Esc on the dirty draft asks; `y` discards. The
    // file was never written.
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none(), "the draft session closed");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_prose_only_and_multi_block_replies_offer_no_draft() {
    // Prose only (no block at all): just an answer
    // (Amendment 2) — no offer, no failure notice,
    // and Enter on the empty input is a send again,
    // not a landing.
    let (mut m, path, bodies) = a8i_setup(
        "a8i-prose",
        vec![
            ai_sse(&["These lines call x and close the function."]),
            ai_sse(&["Follow-up answer."]),
        ],
    );
    ai_ask(&mut m, "Explain these lines.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(
        !ai_notices(&m).iter().any(|n| n.contains("draft")),
        "{:?}",
        ai_notices(&m)
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(m.edit.is_none(), "no draft ever opened");
    assert_eq!(lock_unpoisoned(&bodies).len(), 2, "the Enter sent a follow-up");
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Two fenced blocks: gev never guesses which one
    // is the replacement — no offer, and silently so
    // (the retained named failures are only the
    // cut-off and empty blocks; see the offer-fix
    // tests below).
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-two-blocks",
        vec![
            ai_sse(&["```rust\n    y();\n```\n\nor maybe\n\n```rust\n    z();\n```"]),
            ai_sse(&["Follow-up answer."]),
        ],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(
        !ai_notices(&m).iter().any(|n| n.starts_with("no draft")),
        "{:?}",
        ai_notices(&m)
    );
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none());
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // (Prose around ONE block offered nothing under
    // the original strict rule; the offer fix
    // relaxed it — that case now lives in
    // `a8i_prose_around_one_block_offers_and_lands_only_the_block`.
    // The empty block moved to
    // `a8i_empty_block_names_the_failure_and_offers_nothing`,
    // which also pins its new notice.)
}

#[test]
fn a8i_think_block_before_the_fence_still_extracts() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-think",
        vec![ai_sse(&[
            "<think>Let me reason about ```rust\nnot this\n``` first.</think>\n```rust\n    y();\n}\n```",
        ])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn a() {", "    y();", "}", ""]);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_need_fetch_then_code_block_still_auto_lands_the_draft() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-need",
        vec![
            ai_sse(&["NEED: lines 5-7"]),
            ai_sse(&["```rust\n    y();\n}\n```"]),
        ],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.starts_with("fetching lines 5–7")),
        "{:?}",
        ai_notices(&m)
    );
    assert!(
        m.edit.is_some(),
        "the draft auto-landed after the fetch round"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_identical_proposal_short_circuits_without_a_draft() {
    // The reply's block IS the selected lines,
    // verbatim: the landing compares and refuses to
    // open a pointless dirty session. Under
    // auto-land the comparison runs at the
    // completion itself — no Enter is involved.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-identical",
        vec![ai_sse(&["```rust\n    x();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(m.edit.is_none(), "no edit session opened");
    assert!(m.ai.open, "the panel stayed open");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n == "the proposal matches the selected lines — nothing to draft"),
        "{:?}",
        ai_notices(&m)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_landing_refuses_when_the_lines_moved_under_the_proposal() {
    // The seam-level staleness pin (the plan's §5.3
    // layer 2): the panel is modal, so this is
    // unreachable interactively — the test mutates
    // the model's lines directly, as a future
    // non-modal panel or background reload would.
    // Under auto-land the proposal must be HELD
    // pending for the mutation to precede the
    // landing: a follow-up typed into the input
    // before the completion does exactly that (the
    // Amendment 4 guard), and Enter on the emptied
    // input then attempts the landing.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-stale",
        vec![ai_sse(&["```rust\n    y();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    m.ai.input = "one more thing".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    ai_wait_idle(&mut m);
    assert!(
        m.ai_preview().starts_with("draft ready — Enter"),
        "the proposal was held pending: {}",
        m.ai_preview()
    );
    assert!(m.edit.is_none(), "nothing landed while typing");
    m.lines[1] = "    changed();".to_string();
    m.ai.input.clear();
    m.ai.input_cursor = 0;
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none(), "nothing was drafted");
    assert!(m.ai.open, "the panel stayed open");
    assert!(
        ai_notices(&m).iter().any(|n| n
            == "the selected lines changed since the answer arrived — nothing drafted; re-select and ask again"),
        "{:?}",
        ai_notices(&m)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_title_double_click_selects_the_section_and_the_draft_lands_on_it() {
    // Jojo's manual-gate shape, in-process: click
    // fn b's title text (the whole section becomes
    // the selection), ask for a rewrite in the
    // panel, apply, and the draft is b's buffer
    // with the section replaced.
    let url = ai_stub(vec![ai_sse(&["```rust\nfn b() {\n    y2();\n}\n```"])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let (mut m, path) = temp_model("a8i-title", TWO_ROOT_SRC);
    set_viewport(&mut m, 80, 24, 0);
    // Rows: 0 header, 1 a header, 2 root 4, 3 b
    // header.
    click_at(&mut m, 8, 3);
    click_at(&mut m, 8, 3);
    assert!(m.view_selection.is_some());
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    ai_ask(&mut m, "Rewrite this function.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    assert_eq!(edit.path, vec![1]);
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn b() {", "    y2();", "}"]);
    assert_eq!(
        m.status.as_deref(),
        Some("AI draft — review · Ctrl+S keeps it · Esc discards")
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_new_send_supersedes_a_pending_proposal() {
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-supersede",
        vec![
            ai_sse(&["```rust\n    y();\n}\n```"]),
            ai_sse(&["A plain explanation instead."]),
        ],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    // Hold the proposal pending (the Amendment 4
    // guard: text in the input at the completion),
    // so there IS an offer for the next send to
    // supersede — with an empty input the draft
    // would have auto-landed instead.
    m.ai.input = "wait".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    ai_wait_idle(&mut m);
    assert!(m.ai_preview().starts_with("draft ready — Enter"));
    assert!(m.edit.is_none(), "the proposal was held, not landed");
    // Ask something else instead of applying: the
    // dispatch clears the offer, and the prose
    // reply brings no new one.
    ai_ask(&mut m, "Actually, just explain them.");
    assert!(m.ai.streaming());
    assert!(
        !m.ai_preview().contains("draft ready"),
        "the offer lapsed at dispatch: {}",
        m.ai_preview()
    );
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(m.edit.is_none());
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

/// A refused A8i send: the named notice is in the
/// transcript, nothing is streaming, and — after a
/// beat for any stray dispatch to land — the stub
/// has seen ZERO requests.
fn assert_a8i_refused(m: &Model, bodies: &Arc<std::sync::Mutex<Vec<Vec<u8>>>>, needle: &str) {
    assert!(!m.ai.streaming(), "a refused send never dispatches");
    assert!(
        ai_notices(m).iter().any(|n| n.contains(needle)),
        "notices: {:?}",
        ai_notices(m)
    );
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(
        lock_unpoisoned(bodies).len(),
        0,
        "a refused shape spends no request"
    );
}

#[test]
fn a8i_multi_block_selection_refuses_before_any_request() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.expanded.insert(vec![1]);
    press(&mut m, KeyCode::Char('c')); // compact: the line-4 gap row vanishes
    // Rows: 0 header, 1 a header, 2 body 2, 3 body
    // 3, 4 b header, 5 body 6, 6 body 7 — the drag
    // covers two disjoint blocks ((3,3) and (5,6)).
    drag_rows(&mut m, 3, 5);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    assert_a8i_refused(&m, &bodies, "covers 2 separate blocks");
}

#[test]
fn a8i_cross_section_selection_refuses_before_any_request() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.expanded.insert(vec![1]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body
    // 3, 4 root 4, 5 b header, 6 body 6, 7 body 7.
    // One merged block (3–6) that no single section
    // contains.
    drag_rows(&mut m, 3, 6);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    assert_a8i_refused(&m, &bodies, "isn't inside a single section");
}

#[test]
fn a8i_comments_view_selection_asks_but_a_draft_cannot_land_there() {
    // Comments view is NOT in the send-time refusal
    // set: selection-ask there is shipped behaviour
    // (the PTY smoke pins a comments-view selection
    // ask going out), so the send dispatches as an
    // ordinary ask. The edit refusal lives at the
    // landing: a qualifying reply's landing is
    // attempted at the completion (auto-land) and
    // refuses with edit entry's own wording —
    // comment sections are synthetic and have no
    // edit range to land in.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&[
        "```python\n# Alpha section, rewritten\nx = 1\n```",
    ])]);
    let mut m = Model::new(loaded_for("c.py", COMMENT_RICH_PY));
    set_viewport(&mut m, 80, 24, 0);
    press(&mut m, KeyCode::Char('m'));
    // Comments rows: 0 file header, 1 the line-1
    // root row, 2 Alpha's header, 3 Beta, 4 Gamma.
    drag_rows(&mut m, 2, 2);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite this comment section.");
    ai_wait_idle(&mut m);
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "the comments-view ask went out as asks always have"
    );
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(m.edit.is_none(), "no draft can land in comments view");
    assert!(m.ai.open, "the panel stayed open");
    assert!(
        ai_notices(&m).iter().any(|n| n
            == "editing isn't available in comments view yet — the proposal was discarded"),
        "{:?}",
        ai_notices(&m)
    );
}

#[test]
fn a8i_sectionless_file_selection_refuses_before_any_request() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unused"])]);
    // A genuinely section-less outline: the file is
    // only blank lines, so the outline has rows but
    // NO sections at all, and no selection has a
    // containing section. (Plain text is NOT this
    // case: the generic tier synthesises a whole-
    // file text section for it, which is a real
    // container with an edit range.)
    let mut m = Model::new(loaded_for("blank.txt", "\n\n\n"));
    set_viewport(&mut m, 80, 24, 0);
    drag_rows(&mut m, 1, 2);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    assert_a8i_refused(&m, &bodies, "isn't inside a single section");
}

#[test]
fn a8i_block_outside_the_edit_range_refuses_before_any_request() {
    // The seam pin for the check's last branch: a
    // hand-built target whose single block has a
    // container but runs past the container's
    // editable lines (its section plus trailing
    // gap) — a shape real selections don't produce
    // (an ancestor would contain the span instead),
    // pinned so the branch is exercised, not dead.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    m.ai.session.set_config(ai_test_config(&url));
    m.ai.target = Some(ai::Target {
        title: "selection".to_string(),
        breadcrumb: "two.rs › fn a() {".to_string(),
        start_line: 2,
        end_line: 6,
        blocks: vec![ai::TargetBlock {
            start_line: 2,
            end_line: 6,
            source: "    x();\n}\n\nfn b() {\n    y();".to_string(),
        }],
        source: "    x();\n}\n\nfn b() {\n    y();".to_string(),
        gap: false,
        selection: true,
        container: Some("fn a() {".to_string()),
    });
    m.ai.target_path = Some(vec![0]);
    m.ai.open = true;
    ai_ask(&mut m, "Rewrite these lines.");
    assert_a8i_refused(&m, &bodies, "runs outside its section's editable lines");
}

#[test]
fn a8i_crlf_file_draft_keeps_policy_b_endings() {
    const CRLF_SRC: &str =
        "fn a() {\r\n    x();\r\n}\r\n\r\nfn b() {\r\n    y();\r\n}\r\n";
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&[
        "```rust\n    y();\n    z();\n}\n```",
    ])]);
    let (mut m, path) = temp_model_ext("a8i-crlf", "rs", CRLF_SRC);
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    let endings: Vec<crate::rawfile::Ending> =
        edit.lines.iter().map(|l| l.ending).collect();
    assert_eq!(
        endings,
        vec![
            crate::rawfile::Ending::CrLf,
            crate::rawfile::Ending::CrLf,
            crate::rawfile::Ending::CrLf,
            crate::rawfile::Ending::CrLf,
            crate::rawfile::Ending::CrLf,
        ],
        "every buffer line carries the file's CRLF"
    );
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        "fn a() {\r\n    y();\r\n    z();\r\n}\r\n\r\nfn b() {\r\n    y();\r\n}\r\n"
            .as_bytes(),
        "the saved bytes are CRLF throughout, the rest of the file untouched"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_file_without_a_final_newline_stays_without_one() {
    // The range-at-file-end case: the selection
    // reaches the file's unterminated last line, and
    // the draft's last line must inherit `None` —
    // the saved file gains no trailing newline.
    const NOEOL_SRC: &str = "fn a() {\n    x();\n}";
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&[
        "```rust\n    y();\n}\n```",
    ])]);
    let (mut m, path) = temp_model_ext("a8i-noeol", "rs", NOEOL_SRC);
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body 3.
    drag_rows(&mut m, 2, 3);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        "fn a() {\n    y();\n}".as_bytes(),
        "no trailing newline was invented"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

// ------------------------------------------------
// A8i.1 offer fix: real model reply shapes. Jojo's
// first live use (2026-12-09) got no offer on
// either target kind — the diagnosis (in
// docs/archive/checkpoints/A8I1-RECOVERY.md) is that the only defect was
// extraction's whitespace-only-outside rule: the
// protocol note goes out for both target kinds,
// field-delivered reasoning never reaches the
// answer text, and think-tagged reasoning is
// stripped — but any prose in the content around
// the one block silently killed the offer. The
// rule is now: exactly one complete fenced block
// is the proposal, prose regardless (the landing
// only ever inserts the block's lines).
// ------------------------------------------------

/// A title double-click counterpart of `a8i_setup`: fn b's
/// title text clicked (the whole section is the
/// selection), the panel open on that selection
/// against a recording stub serving `responses`.
fn a8i_title_setup(
    name: &str,
    responses: Vec<String>,
) -> (Model, std::path::PathBuf, Arc<std::sync::Mutex<Vec<Vec<u8>>>>) {
    let (url, bodies) = ai_stub_recording(responses);
    let (mut m, path) = temp_model(name, TWO_ROOT_SRC);
    set_viewport(&mut m, 80, 24, 0);
    // Rows: 0 header, 1 a header, 2 root 4, 3 b
    // header.
    click_at(&mut m, 8, 3);
    click_at(&mut m, 8, 3);
    assert!(m.view_selection.is_some());
    open_ai_on_selection(&mut m, &url);
    (m, path, bodies)
}

/// An SSE response whose reasoning arrives in the
/// provider's `reasoning` delta field (OpenRouter
/// style), the content chunks after it — the way
/// reasoning models actually deliver in this
/// codebase: reasoning and content are separate
/// streams, the session routes reasoning to its
/// own outcome, and only content reaches the
/// answer entry the extractor reads.
fn ai_sse_reasoning_field(reasoning: &str, contents: &[&str]) -> String {
    let mut events: Vec<String> = vec![
        serde_json::json!({"choices":[{"delta":{"reasoning": reasoning}}]}).to_string(),
    ];
    for c in contents {
        events.push(
            serde_json::json!({"choices":[{"delta":{"content": c}}]}).to_string(),
        );
    }
    let refs: Vec<&str> = events.iter().map(|s| s.as_str()).collect();
    ai_sse_events(&refs)
}

/// Same, with the DeepSeek-style `reasoning_content`
/// delta field.
fn ai_sse_reasoning_content_field(reasoning: &str, contents: &[&str]) -> String {
    let mut events: Vec<String> = vec![
        serde_json::json!({"choices":[{"delta":{"reasoning_content": reasoning}}]})
            .to_string(),
    ];
    for c in contents {
        events.push(
            serde_json::json!({"choices":[{"delta":{"content": c}}]}).to_string(),
        );
    }
    let refs: Vec<&str> = events.iter().map(|s| s.as_str()).collect();
    ai_sse_events(&refs)
}

#[test]
fn a8i_title_double_click_think_tags_plus_block_auto_lands_the_draft() {
    // Shape (a) on a title double-click target: think
    // content inline in the reply (tags in the
    // content stream), then exactly one block —
    // the think strip leaves the block, and the
    // draft auto-lands on the clicked section.
    let (mut m, path, _bodies) = a8i_title_setup(
        "a8i-fix-a-title",
        vec![ai_sse(&[
            "<think>The user wants a comment on fn b.</think>\n```rust\nfn b() {\n    // Does y.\n    y();\n}\n```",
        ])],
    );
    ai_ask(&mut m, "Add a short comment at the top of this function.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    assert_eq!(edit.path, vec![1]);
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn b() {", "    // Does y.", "    y();", "}"]);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_prose_around_one_block_auto_lands_only_the_block() {
    // Shape (b), the offer fix's core: prose
    // BEFORE the block (a chat-style lead-in) —
    // the draft auto-lands, and the landing
    // splices the block's lines only: the prose
    // is in the buffer nowhere, because the
    // landing consumes the block, never the
    // reply around it.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-b-before",
        vec![ai_sse(&[
            "Here is the replacement:\n\n```rust\n    x();\n    z();\n}\n```",
        ])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn a() {", "    x();", "    z();", "}", ""]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Prose AFTER the block (a closing remark):
    // same offer.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-b-after",
        vec![ai_sse(&[
            "```rust\n    x();\n    z();\n}\n```\n\nThis adds the z call before the close.",
        ])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_title_double_click_prose_around_block_auto_lands_the_draft() {
    // Shape (b) on a title double-click target — Jojo's
    // exact first attempt ("add a short comment at
    // top this function" on a clicked function):
    // the protocol note went out (asserted on the
    // recorded request), the reply is chat-shaped,
    // and the draft now auto-lands on it.
    let (mut m, path, bodies) = a8i_title_setup(
        "a8i-fix-b-title",
        vec![ai_sse(&[
            "Sure — here is the function with the comment added:\n\n```rust\nfn b() {\n    // Does y.\n    y();\n}\n```",
        ])],
    );
    ai_ask(&mut m, "Add a short comment at the top of this function.");
    ai_wait_idle(&mut m);
    {
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1);
        let text = String::from_utf8_lossy(&seen[0]).into_owned();
        assert!(text.contains("[gev note:"), "note missing: {text}");
    }
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    assert_eq!(edit.path, vec![1]);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_reasoning_field_reply_auto_lands_the_draft() {
    // Shape (c), drag target: reasoning delivered
    // in the provider's `reasoning` field — it
    // lands in its own Thinking entry, the answer
    // entry holds content only, and the block-only
    // content auto-lands as the draft.
    let (mut m, path, bodies) = a8i_setup(
        "a8i-fix-c-drag",
        vec![ai_sse_reasoning_field(
            "The user wants these lines rewritten with z.",
            &["```rust\n    x();\n    z();\n}\n```"],
        )],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    {
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1);
        let text = String::from_utf8_lossy(&seen[0]).into_owned();
        assert!(text.contains("[gev note:"), "note missing: {text}");
    }
    assert!(
        m.ai.entries.iter().any(|e| matches!(e, AiEntry::Thinking { .. })),
        "the reasoning arrived as a thinking entry"
    );
    assert!(m.edit.is_some(), "the draft auto-landed");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_title_double_click_reasoning_field_reply_auto_lands_the_draft() {
    // Shape (c) on a title double-click target.
    let (mut m, path, _bodies) = a8i_title_setup(
        "a8i-fix-c-title",
        vec![ai_sse_reasoning_field(
            "Add a comment at the top of fn b.",
            &["```rust\nfn b() {\n    // Does y.\n    y();\n}\n```"],
        )],
    );
    ai_ask(&mut m, "Add a short comment at the top of this function.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_reasoning_content_field_reply_auto_lands_the_draft() {
    // Shape (c) via the DeepSeek-style
    // `reasoning_content` field: same routing,
    // same auto-land.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-c-rc",
        vec![ai_sse_reasoning_content_field(
            "Rewrite with z.",
            &["```rust\n    x();\n    z();\n}\n```"],
        )],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_reasoning_field_and_prose_around_block_auto_lands_the_draft() {
    // Jojo's composite live shape: reasoning in
    // its own field (the panel showed `▸ thinking`)
    // AND chat prose around the block in the
    // content. Before the offer fix this died on
    // the prose; now the block auto-lands as the
    // draft at the completion.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-c-composite",
        vec![ai_sse_reasoning_field(
            "The user wants a comment added at the top.",
            &["Here's the updated function:\n\n```rust\n    x();\n    z();\n}\n```"],
        )],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    let edit = m.edit.as_ref().expect("the draft auto-landed");
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn a() {", "    x();", "    z();", "}", ""]);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_unclosed_fence_names_the_failure_and_offers_nothing() {
    // A retained refusal, now VISIBLE: the reply
    // starts a block and never closes it (the
    // truncated-reply shape). No offer — but the
    // panel names the failure instead of leaving
    // the user to wonder whether the request was
    // understood. Enter on the empty input is a
    // send again, not a landing.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-unclosed",
        vec![
            ai_sse(&["Here is the replacement:\n\n```rust\n    x();\n    z();"]),
            ai_sse(&["Follow-up answer."]),
        ],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(
        ai_notices(&m).iter().any(|n| n
            == "no draft — the reply's code block was cut off before it closed; ask again"),
        "{:?}",
        ai_notices(&m)
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(m.edit.is_none(), "no draft ever opened");
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Same on a title double-click target.
    let (mut m, path, _bodies) = a8i_title_setup(
        "a8i-fix-unclosed-title",
        vec![ai_sse(&["```rust\nfn b() {\n    // Does y.\n    y();"])],
    );
    ai_ask(&mut m, "Add a short comment at the top of this function.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(
        ai_notices(&m).iter().any(|n| n
            == "no draft — the reply's code block was cut off before it closed; ask again"),
        "{:?}",
        ai_notices(&m)
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_empty_block_names_the_failure_and_offers_nothing() {
    // The other retained refusal, now visible: one
    // complete block, all whitespace inside — the
    // empty rule (a model failing, not a deletion
    // request), named in the panel.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-fix-empty-block",
        vec![ai_sse(&["```rust\n\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(!m.ai_preview().contains("draft ready"));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n == "no draft — the reply's code block was empty"),
        "{:?}",
        ai_notices(&m)
    );
    assert!(m.edit.is_none());
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

// ------------------------------------------------
// A8i.1 auto-land follow-up (Amendment 4): the
// draft lands at the completion — the Enter
// approval gate is gone, the draft/save
// distinction is the safety boundary. The one
// guard: a non-empty input at the completion
// holds the proposal pending behind the old
// Enter offer. And a landed block wider than
// the selection (it repeats the lines beside
// the range) words its draft status with a
// duplication warning — advisory only.
// ------------------------------------------------

#[test]
fn a8i_typing_a_follow_up_holds_the_proposal_for_enter() {
    // The guard branch, pinned end to end: the
    // user starts typing a follow-up while the
    // turn is in flight, so at the completion the
    // input is non-empty and auto-land must NOT
    // yank them into the editor. The proposal
    // stays pending with the Enter-to-apply offer
    // exactly as before auto-land; clearing the
    // input and pressing Enter then lands it.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-autoland-hold",
        vec![ai_sse(&["```rust\n    x();\n    z();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    m.ai.input = "hold on".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    ai_wait_idle(&mut m);
    assert!(m.ai.open, "the panel stayed open");
    assert!(m.edit.is_none(), "nothing landed while typing");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.starts_with("draft ready — Enter")),
        "{:?}",
        ai_notices(&m)
    );
    assert!(
        m.ai_preview().starts_with("draft ready — Enter"),
        "{}",
        m.ai_preview()
    );
    // Clear the input, Enter: the held proposal
    // lands through the same path.
    m.ai.input.clear();
    m.ai.input_cursor = 0;
    press(&mut m, KeyCode::Enter);
    assert!(!m.ai.open, "the panel closed into the draft");
    let edit = m.edit.as_ref().expect("the held draft landed");
    let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, vec!["fn a() {", "    x();", "    z();", "}", ""]);
    assert_eq!(
        m.status.as_deref(),
        Some("AI draft — review · Ctrl+S keeps it · Esc discards")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_span_warning_when_the_block_repeats_the_following_lines() {
    // Jojo's live shape: a small selection, a
    // block that runs past it and repeats the
    // file lines standing after the range — the
    // draft now holds those lines twice, and its
    // status says so. (The block's tail — blank,
    // `fn b() {`, `y();` — aligns with the three
    // following lines; the blank is trivial, the
    // two code lines are the non-trivial run.)
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-span-tail",
        vec![ai_sse(&[
            "```rust\n    x();\n    z();\n}\n\nfn b() {\n    y();\n```",
        ])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the wide draft still landed");
    assert_eq!(
        m.status.as_deref(),
        Some(
            "AI draft — review · Ctrl+S keeps it · Esc discards · the reply looks wider than the selection — check for duplicated lines"
        )
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_span_warning_when_the_block_repeats_the_preceding_lines() {
    // The head twin: the block opens by repeating
    // the two lines standing immediately before
    // the selection (the def line and the first
    // body line), then carries the replacement —
    // the draft holds the repeated pair twice.
    const PY_SRC: &str = "def a():\n    x = 1\n    y = 2\n    z = 3\n";
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&[
        "```python\ndef a():\n    x = 1\n    y = 22\n    z = 3\n```",
    ])]);
    let (mut m, path) = temp_model_ext("a8i-span-head", "py", PY_SRC);
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body line 2,
    // 3 body line 3, 4 body line 4 — select lines
    // 3–4.
    drag_rows(&mut m, 3, 4);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the wide draft still landed");
    assert_eq!(
        m.status.as_deref(),
        Some(
            "AI draft — review · Ctrl+S keeps it · Esc discards · the reply looks wider than the selection — check for duplicated lines"
        )
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_span_no_warning_for_a_same_span_replacement() {
    // The clean case the rule must never trip: a
    // block that replaces exactly the selected
    // lines, its tail and head matching nothing
    // beside the range — the status is the plain
    // AI-draft line, no warning suffix.
    let (mut m, path, _bodies) = a8i_setup(
        "a8i-span-clean",
        vec![ai_sse(&["```rust\n    x();\n    z();\n}\n```"])],
    );
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    assert_eq!(
        m.status.as_deref(),
        Some("AI draft — review · Ctrl+S keeps it · Esc discards")
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn a8i_span_no_warning_for_a_single_line_overlap() {
    // One line in common is not a warning: the
    // block runs one line past the selection and
    // that line (`fn b() {`) also stands first
    // after the range — a single aligned
    // non-trivial line, below the two-line bar.
    // The draft lands unwarned (the conservative
    // rule's known blind spot, pinned as such).
    const ADJACENT_SRC: &str = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&[
        "```rust\n    z();\n}\nfn b() {\n```",
    ])]);
    let (mut m, path) = temp_model_ext("a8i-span-one", "rs", ADJACENT_SRC);
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body line 2,
    // 3 body line 3, 4 b header — select lines
    // 2–3 of fn a.
    drag_rows(&mut m, 2, 3);
    open_ai_on_selection(&mut m, &url);
    ai_ask(&mut m, "Rewrite these lines.");
    ai_wait_idle(&mut m);
    assert!(m.edit.is_some(), "the draft auto-landed");
    assert_eq!(
        m.status.as_deref(),
        Some("AI draft — review · Ctrl+S keeps it · Esc discards")
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

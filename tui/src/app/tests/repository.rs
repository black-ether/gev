use super::super::ai_panel::{SettingId, SETTING_ROWS};
use super::*;
use crate::state::PersistedState;

fn l4c1_norm(path: &std::path::Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut norm = resolved.to_string_lossy().replace('\\', "/");
    if let Some(unc) = norm.strip_prefix("//?/UNC/") {
        norm = format!("//{unc}");
    } else if let Some(plain) = norm.strip_prefix("//?/") {
        norm = plain.to_string();
    }
    norm
}

#[test]
fn l4c1_repository_metadata_resolves_relative_to_opened_file_and_tracks_git_states() {
    let (mut m, dir, file) = l4c1_repo_model("states");
    let meta = m.repo.clone().expect("repository metadata collected");
    assert_eq!(meta.root, l4c1_norm(&dir), "root resolved from the opened file");
    assert_eq!(meta.name, dir.file_name().unwrap().to_string_lossy());
    assert!(meta.working_dir.is_some());
    assert!(meta.branch.is_some() && !meta.detached);
    assert_eq!(meta.head.as_deref().map(str::len), Some(40), "full HEAD id");
    assert_eq!(
        meta.file_status.state,
        crate::repo::FileGitState::Clean,
        "tracked clean"
    );

    // External unstaged modification: the throttled poll notices
    // without an explicit dirty mark, on a worker thread.
    std::fs::write(&file, "fn a() {\n    changed();\n}\n").unwrap();
    m.repo_last_refresh = Some(
        std::time::Instant::now() - std::time::Duration::from_secs(10),
    );
    m.poll_repo_metadata();
    assert!(m.repo_inflight, "an external-tick refresh started");
    m.wait_for_repo_metadata();
    assert_eq!(
        m.repo.as_ref().unwrap().file_status.state,
        crate::repo::FileGitState::Modified
    );

    // Staged change.
    l4c1_git(&dir, &["add", "sub/sample.rs"]);
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    let staged = &m.repo.as_ref().unwrap().file_status;
    assert_eq!(staged.state, crate::repo::FileGitState::Staged);
    assert!(staged.staged && !staged.unstaged);

    // Simultaneous staged and unstaged changes are preserved.
    std::fs::write(&file, "fn a() {\n    staged_and_modified();\n}\n").unwrap();
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    let both = &m.repo.as_ref().unwrap().file_status;
    assert_eq!(both.state, crate::repo::FileGitState::StagedModified);
    assert!(both.staged && both.unstaged);
    assert_eq!(both.index, Some('M'));
    assert_eq!(both.worktree, Some('M'));

    // Untracked file opened as its own document.
    let untracked_path = dir.join("untracked.rs");
    std::fs::write(&untracked_path, "fn u() {}\n").unwrap();
    let mut u = l4c1_model_at(&untracked_path);
    u.wait_for_repo_metadata();
    assert_eq!(
        u.repo.as_ref().unwrap().file_status.state,
        crate::repo::FileGitState::Untracked
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn l4c1_detached_head_non_repository_and_unavailable_git_are_graceful() {
    let (mut m, dir, _file) = l4c1_repo_model("detached");
    l4c1_git(&dir, &["checkout", "-q", "--detach", "HEAD"]);
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    let meta = m.repo.as_ref().expect("detached repo still has metadata");
    assert!(meta.detached);
    assert_eq!(meta.branch, None);
    assert!(meta.head.as_deref().is_some_and(|h| h.len() == 40));
    assert!(
        m.repo_bar_text(80).contains("detached"),
        "detached HEAD is presented explicitly: {}",
        m.repo_bar_text(80)
    );
    std::fs::remove_dir_all(&dir).ok();

    // A file outside any repository: no metadata, no bar row,
    // editing still works.
    let outside = std::env::temp_dir().join(format!(
        "gev-l4c1-outside-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).unwrap();
    let file = outside.join("plain.rs");
    std::fs::write(&file, "fn p() {\n    x();\n}\n").unwrap();
    let mut m = l4c1_model_at(&file);
    m.wait_for_repo_metadata();
    assert!(m.repo.is_none(), "non-repository files have no metadata");
    assert!(!m.repo_bar_shown());
    m.term_size = (80, 42);
    m.area = Rect::new(0, 0, 80, 20);
    assert!(m.repo_bar_text(80).is_empty());
    let expected_height = (m.rows.len() - 1 + 2 + 1) as u16;
    assert_eq!(
        m.desired_height(),
        expected_height,
        "no repository bar row is reserved"
    );
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some(), "editing is unaffected by unavailable metadata");
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none());
    std::fs::remove_dir_all(&outside).ok();
}

#[test]
fn l4c1_metadata_refreshes_after_save_reload_and_distinguishes_unsaved_buffer() {
    let (mut m, dir, file) = l4c1_repo_model("refresh");
    let original = "fn a() {\n    x();\n}\n";
    m.term_size = (100, 42);
    m.area = Rect::new(0, 0, 100, 20);

    // Enter edit, mutate the buffer: the Git status stays Clean
    // while a separate unsaved-buffer marker appears.
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    type_text(&mut m, "x");
    assert!(m.edit.as_ref().unwrap().dirty);
    let bar = m.repo_bar_text(100);
    assert!(bar.contains("Clean"), "Git status remains from disk: {bar}");
    assert!(bar.contains("unsaved buffer"), "unsaved buffer distinguished: {bar}");

    // Save refreshes metadata: the disk now differs from HEAD.
    press_ctrl_s(&mut m);
    m.wait_for_repo_metadata();
    assert_eq!(
        m.repo.as_ref().unwrap().file_status.state,
        crate::repo::FileGitState::Modified,
        "save triggered a repository refresh"
    );
    let bar = m.repo_bar_text(100);
    assert!(bar.contains("Modified"));
    assert!(!bar.contains("unsaved buffer"), "buffer is clean after save: {bar}");

    // Reload refreshes metadata as well.
    std::fs::write(&file, original).unwrap();
    m.reload_from_disk();
    m.wait_for_repo_metadata();
    assert_eq!(
        m.repo.as_ref().unwrap().file_status.state,
        crate::repo::FileGitState::Clean,
        "reload triggered a repository refresh"
    );

    // External change detection is throttled: immediately after a
    // collection nothing is in flight, and the due tick polls again.
    std::fs::write(&file, "fn a() {\n    external();\n}\n").unwrap();
    m.poll_repo_metadata();
    assert!(!m.repo_inflight, "throttled: no immediate second collection");
    m.repo_last_refresh = Some(
        std::time::Instant::now() - std::time::Duration::from_secs(10),
    );
    m.poll_repo_metadata();
    m.wait_for_repo_metadata();
    assert_eq!(
        m.repo.as_ref().unwrap().file_status.state,
        crate::repo::FileGitState::Modified,
        "external change detected by the throttled poll"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn l4c1_recording_carries_initial_repository_and_emits_only_on_change() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home("http://127.0.0.1:9");
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());

    let (mut m, dir, file) = l4c1_repo_model("record");
    // Metadata is available before the logger starts → session_start
    // carries it.
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured");
    let session_id = m.ai.session.id().to_string();
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    assert_eq!(events.len(), 1, "one session_start: {events:?}");
    assert_eq!(events[0]["kind"], "session_start");
    assert_eq!(events[0]["session_id"], session_id);
    let meta = m.repo.as_ref().expect("metadata available").clone();
    let start_repo = &events[0]["repository"];
    assert_eq!(start_repo["root"], meta.root, "full root path recorded");
    assert_eq!(start_repo["working_dir"], meta.working_dir.as_deref().unwrap());
    assert_eq!(start_repo["name"], meta.name);
    assert_eq!(start_repo["branch"], meta.branch.as_deref().unwrap());
    assert_eq!(start_repo["head"], meta.head.as_deref().unwrap(), "full commit id");
    assert_eq!(start_repo["file_status"]["state"], "clean");
    assert!(!events[0]["title"].as_str().is_some_and(|_| true));
    assert!(start_repo.get("diff").is_none());
    assert!(start_repo.get("remote").is_none());

    // Disk change → metadata change → exactly one repository_update.
    std::fs::write(&file, "fn a() {\n    changed();\n}\n").unwrap();
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    let events = read_log_events(&session);
    assert_eq!(events.len(), 2, "one update event: {events:?}");
    assert_eq!(events[1]["kind"], "repository_update");
    assert_eq!(events[1]["session_id"], session_id);
    assert_eq!(events[1]["repository"]["file_status"]["state"], "modified");
    assert!(events.iter().all(|e| e["kind"] != "metadata_update"));

    // Same metadata re-collected → no redundant event.
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    let events = read_log_events(&session);
    assert_eq!(
        events.iter().filter(|e| e["kind"] == "repository_update").count(),
        1,
        "no redundant repository_update events: {events:?}"
    );

    // Transition out of a repository: explicit null.
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    assert!(m.repo.is_none());
    let events = read_log_events(&session);
    assert_eq!(events.len(), 3, "out-of-repo transition recorded: {events:?}");
    assert_eq!(events[2]["kind"], "repository_update");
    assert!(
        events[2]["repository"].is_null(),
        "unavailable metadata is explicit null: {}",
        events[2]
    );
    m.mark_repo_dirty();
    m.wait_for_repo_metadata();
    assert_eq!(read_log_events(&session).len(), 3, "no duplicate null event");
    for event in &read_log_events(&session) {
        assert_eq!(event["session_id"], session_id, "native identity preserved");
    }
    drop(m);
    std::fs::remove_dir_all(&home).ok();
    std::fs::remove_dir_all(&log_dir).ok();
}

#[test]
fn l4c1_repository_bar_visible_without_panel_setting_persists_and_reclaims_row() {
    let (dir, state_path) = state_home("l4c1-bar");
    let (mut m, repo_dir, file) = l4c1_repo_model("bar");
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    set_viewport_framed(&mut m, 80, 24, 0);
    assert!(!m.ai.open, "the repository bar is independent of the AI panel");
    assert!(m.repo_bar_shown(), "shown by default when metadata is available");
    let height_with = m.desired_height();
    let content_with = m.content_height();
    let lines = draw_text(&mut m, 80, height_with);
    let bar_row = lines
        .iter()
        .find(|line| line.contains(" · "))
        .expect("repository bar row is drawn");
    let meta = m.repo.as_ref().unwrap();
    assert!(bar_row.contains(&meta.name), "repo directory name: {bar_row:?}");
    assert!(
        bar_row.contains(meta.branch.as_deref().unwrap()),
        "branch: {bar_row:?}"
    );
    assert!(
        bar_row.contains(&meta.short_head().unwrap()),
        "abbreviated HEAD: {bar_row:?}"
    );
    assert!(bar_row.contains("Clean"), "file status: {bar_row:?}");
    // Existing footer controls are preserved on their own row.
    assert!(
        lines.iter().any(|line| line.contains("←/→ fold")),
        "footer controls preserved: {lines:?}"
    );

    // Hide through the existing inline settings mechanism.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    let repo_idx = SETTING_ROWS
        .iter()
        .position(|r| *r == SettingId::RepoBar)
        .expect("repository bar setting row exists");
    for _ in 0..repo_idx {
        press(&mut m, KeyCode::Down);
    }
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::RepoBar);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert!(!m.repo_bar_enabled, "setting hides the bar");
    let state_text = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        state_text.contains("repo_bar = false"),
        "persistent setting written: {state_text}"
    );

    // Next run restores the hidden preference and reclaims the row.
    let stored = crate::state::load_from_path(&state_path);
    assert_eq!(stored.repo_bar, Some(false));
    let mut m2 = l4c1_model_at(&file);
    m2.attach_state(Some(state_path.clone()), stored, false);
    m2.wait_for_repo_metadata();
    assert!(m2.repo.is_some(), "metadata still retained internally");
    assert!(!m2.repo_bar_shown(), "stored hide applies");
    set_viewport_framed(&mut m2, 80, 24, 0);
    assert_eq!(
        m2.desired_height(),
        height_with - 1,
        "hiding the bar reclaims its row from the viewport"
    );
    assert_eq!(
        m2.content_height(),
        content_with + 1,
        "content area reclaims the row"
    );
    let h2 = m2.desired_height();
    let lines = draw_text(&mut m2, 80, h2);
    assert!(
        !lines.iter().any(|line| line.contains(&m2.repo.as_ref().unwrap().name) && line.contains("Clean")),
        "hidden bar is not drawn: {lines:?}"
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&repo_dir).ok();
}

#[test]
fn l4c1_repository_bar_narrow_width_retains_full_metadata() {
    let (mut m, dir, _file) = l4c1_repo_model("narrow");
    let meta = m.repo.clone().unwrap();
    let narrow = m.repo_bar_text(10);
    assert!(!narrow.is_empty());
    assert!(
        unicode_width::UnicodeWidthStr::width(narrow.as_str()) <= 10,
        "bar fits the narrow width: {narrow:?}"
    );
    set_viewport_framed(&mut m, 12, 10, 0);
    let narrow_h = m.desired_height();
    let lines = draw_text(&mut m, 12, narrow_h);
    assert_eq!(lines.len(), narrow_h as usize);
    // Full metadata is still held internally, not truncated in place.
    let still = m.repo.as_ref().unwrap();
    assert_eq!(still.head, meta.head);
    assert_eq!(still.root, meta.root);
    assert_eq!(still.branch, meta.branch);
    assert_eq!(m.repo_bar_text(0), "");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn l4c1_short_session_id_is_last_eight_scalars_prefixed_only_when_longer() {
    assert_eq!(crate::app::ai_panel::short_session_id("abc"), "abc");
    assert_eq!(crate::app::ai_panel::short_session_id("12345678"), "12345678");
    assert_eq!(
        crate::app::ai_panel::short_session_id("0123456789abcdef"),
        "…89abcdef"
    );
    // Unicode scalar values, not bytes.
    assert_eq!(
        crate::app::ai_panel::short_session_id("αβγδεζηθικλμ"),
        "…εζηθικλμ"
    );
}

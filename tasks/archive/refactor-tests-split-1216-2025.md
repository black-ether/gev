# refactor: split app/tests.rs into feature test modules

Agent: Coder S (Hermes, profile coder-s)
Started: 2026-12-16 20:25 +0800 CST
Completed: 2026-12-16 20:53 +0800 CST

## Original prompt

# Structural cleanup — app/tests.rs

Target: `tui/src/app/tests.rs` (~20,743 lines).

Follow AGENTS.md and work against the current HEAD.

## Objective

Mechanically split the monolithic application test file into feature-specific test modules. Improve source locality without changing test behavior or production code.

## Proposed boundaries

The following ranges are indicative, based on the current source outline:

| Module | Original lines |
|---|---|
| theme_state.rs | 14–1061 |
| navigation.rs | 1063–1576 |
| editing.rs | 1578–2580 |
| mouse_clipboard.rs | 2582–3599 |
| chrome.rs | 3601–3966 |
| ai_chat.rs | 3968–4717 |
| provider_state.rs | 4719–5672 |
| provider_forms.rs | 5674–8458 |
| provider_config.rs | 8460–10652 |
| ai_selection.rs | 10654–12345 |
| find.rs | 12347–12623 |
| fetch_stream.rs | 12625–13871 |
| ai_drafts.rs | 13873–15187 |
| commands.rs | 15189–17200 |
| settings.rs | 17202–18247 |
| shortcuts.rs / repository.rs | 18249–20743 |

Keep tests.rs as the parent module containing module declarations and shared fixtures, helpers and synchronization primitives.

## Assessment

Inspect the actual test functions and helper dependencies before extraction. Do not blindly cut at the supplied line numbers.

If the proposed boundaries are broadly compatible, proceed directly. Adjust boundaries where necessary.

Preserve shared environment locks, temporary-directory fixtures and other synchronization mechanisms. Do not duplicate them per module.

Rust Analyzer currently reports 14 E0133 diagnostics in tests.rs. Check whether Cargo reproduces them. Report the discrepancy if it does not. Do not change the Rust edition or introduce unsafe blocks as part of this cleanup.

## Constraints

- Move existing tests without rewriting their bodies or assertions.
- Preserve test attributes, comments, fixtures and synchronization.
- Account for module-relative paths and changed fully qualified test names where necessary.
- No new tests, dependencies or abstractions.
- No production behavior changes.
- No unrelated formatting or warning cleanup.

## Verification

Reuse the recent passing baseline if still applicable.

Check that the original test inventory is preserved. Run the editor test suite once after extraction and compare the test counts.

No release build is required for this test-only refactor.

Commit the completed extraction. Report the resulting module structure, approximate line counts, test results and any deviations.

Stop after this file. Do not push or merge.\
>
> # Structural cleanup — app/tests.rs
>
> Target: `tui/src/app/tests.rs` (~20,743 lines).
>
> Follow AGENTS.md and work against the current HEAD.
>
> ## Objective
>
> Mechanically split the monolithic application test file into feature-specific test modules. Improve source locality without changing test behavior or production code.
>
> ## Proposed boundaries
>
> The following ranges are indicative, based on the current source outline:
>
> | Module | Original lines |
> |---|---|
> | theme_state.rs | 14–1061 |
> | navigation.rs | 1063–1576 |
> | editing.rs | 1578–2580 |
> | mouse_clipboard.rs | 2582–3599 |
> | chrome.rs | 3601–3966 |
> | ai_chat.rs | 3968–4717 |
> | provider_state.rs | 4719–5672 |
> | provider_forms.rs | 5674–8458 |
> | provider_config.rs | 8460–10652 |
> | ai_selection.rs | 10654–12345 |
> | find.rs | 12347–12623 |
> | fetch_stream.rs | 12625–13871 |
> | ai_drafts.rs | 13873–15187 |
> | commands.rs | 15189–17200 |
> | settings.rs | 17202–18247 |
> | shortcuts.rs / repository.rs | 18249–20743 |
>
> Keep tests.rs as the parent module containing module declarations and shared fixtures, helpers and synchronization primitives.
>
> ## Assessment
>
> Inspect the actual test functions and helper dependencies before extraction. Do not blindly cut at the supplied line numbers.
>
> If the proposed boundaries are broadly compatible, proceed directly. Adjust boundaries where necessary.
>
> Preserve shared environment locks, temporary-directory fixtures and other synchronization mechanisms. Do not duplicate them per module.
>
> Rust Analyzer currently reports 14 E0133 diagnostics in tests.rs. Check whether Cargo reproduces them. Report the discrepancy if it does not. Do not change the Rust edition or introduce unsafe blocks as part of this cleanup.
>
> ## Constraints
>
> - Move existing tests without rewriting their bodies or assertions.
> - Preserve test attributes, comments, fixtures and synchronization.
> - Account for module-relative paths and changed fully qualified test names where necessary.
> - No new tests, dependencies or abstractions.
> - No production behavior changes.
> - No unrelated formatting or warning cleanup.
>
> ## Verification
>
> Reuse the recent passing baseline if still applicable.
>
> Check that the original test inventory is preserved. Run the editor test suite once after extraction and compare the test counts.
>
> No release build is required for this test-only refactor.
>
> Commit the completed extraction. Report the resulting module structure, approximate line counts, test results and any deviations.
>
> Stop after this file. Do not push or merge.

## Requirements checklist

- [x] Inventory every top-level item (tests, helpers, fixtures, impls) before extraction.
- [x] Confirm or adjust the proposed boundaries against the real test/helper graph.
- [x] One home for shared locks, temp-dir fixtures and sync primitives; no duplication.
- [x] Check the 14 E0133 diagnostics against Cargo; report a discrepancy.
- [x] Test bodies, attributes, comments and fixtures preserved verbatim.
- [x] Module-relative paths and fully qualified test names accounted for.
- [x] No new tests, dependencies, abstractions, production changes or formatting churn.
- [x] Test inventory preserved; editor suite run once with counts compared to the baseline.
- [x] Commit the extraction; report structure, line counts, results and deviations.

## Report

Outcome: done.

What changed: `tui/src/app/tests.rs` (20,743 lines) is now a 1,312-line parent holding
the module declarations, the 82 shared fixtures/helpers and the two synchronization
primitives (`HOME_LOCK` + `lock_unpoisoned`, `EnvRestore`, `ConfigHome`, `TempAiHome`
and their impls), plus 17 feature test modules under `tui/src/app/tests/`.
No production file changed.

How: every top-level item was parsed with a literal-aware span scanner (comments,
attributes, raw and continued string literals) and assigned by the proposed boundaries.
Helpers used by two or more destination modules were promoted to the parent, then the
promotion was closed transitively over helper→helper calls and struct→impl pairs, so no
child depends on another child. Every other helper travelled with the single module that
uses it. Section-header comment blocks travel with the section they introduce. Test
bodies are byte-identical to HEAD (649 item blocks checked, all but the 17 generated
`mod` lines found verbatim); each module's header imports were derived from the code its
items actually reference, so no new warnings appear.

Verification:
- Baseline at HEAD 4f66ecc: `cd tui && cargo test --lib` → 742 passed, 0 failed, 0 ignored.
- After: `cd tui && cargo test --lib` → 742 passed, 0 failed, 0 ignored (52.20 s).
- `cargo test --lib -- --list` before/after: 742 `: test$` entries each, 477 `app::tests::*`
  each, leaf-name multiset identical (only the module path changed, 477 paths).
- Item partition: 632 items before (477 tests + 155 helpers/fixtures/impls) and 632 after;
  name+kind multiset identical; comment-line multiset identical (3,452 lines each).
- `cargo check --tests`: original 2 warnings (`unused variable: home`, `variable does not
  need to be mutable`), unchanged; no errors, no new warnings. `cargo check --lib` clean.

Left over: none. Judgement calls, all recorded below.

### Module structure

```
tui/src/app/tests.rs                    1312 lines    0 tests    82 shared items + 17 mods
tui/src/app/tests/theme_state.rs        1026          32          3 helpers
tui/src/app/tests/navigation.rs          406          18          1
tui/src/app/tests/editing.rs             949          34          3
tui/src/app/tests/mouse_clipboard.rs     935          34          0
tui/src/app/tests/chrome.rs              353          16          1
tui/src/app/tests/ai_chat.rs             504           9          0
tui/src/app/tests/provider_state.rs      903          20          5
tui/src/app/tests/provider_forms.rs     2772          48          5
tui/src/app/tests/provider_config.rs    2013          47          6
tui/src/app/tests/ai_selection.rs       1573          47          5
tui/src/app/tests/find.rs                282          11          2
tui/src/app/tests/fetch_stream.rs       1135          35         11
tui/src/app/tests/ai_drafts.rs          1320          35         10
tui/src/app/tests/commands.rs           1948          34          9
tui/src/app/tests/settings.rs            921          22          1
tui/src/app/tests/shortcuts.rs          2102          28         10
tui/src/app/tests/repository.rs          373           7          1
                                       20827         477        155
```

+84 lines against HEAD: 17 module headers, 17 `mod` declarations and their blank lines.
Every test body, attribute and comment is unchanged.

### Deviations from the supplied boundaries

1. `settings` ends at original line 18136, not 18247. The C3.3A section (`c33a_registry_resolves_and_dispatches_view_edit_and_ask_actions`, original 18137–18248) is a keybinding-registry
   dispatch test, so it went to `shortcuts`.
2. The C3.3B/L4.3b.1 boundary shifted: the L4.3b.1 section (original 18249–18329, the two
   `ai_panel_chrome_shows_short_native_session_id…` / `ai_panel_shows_accepted_question_title…`
   tests) is panel-chrome presentation and went to `ai_chat`; the shortcut grid starts at 18330.
3. The last supplied band covered two modules and three non-adjacent sections. `repository`
   is the L4.3c.1 section only (original 18816–19243, 7 tests). `shortcuts` takes the two
   grid sections plus C3.3C effective-bindings/rebinding (18330–18815, 19244–20743) and the
   C3.3A test, i.e. 28 tests in three regions of the original file.
4. All other boundaries matched the supplied table. Two unrelated-looking sections stay
   where the source had them: the `ai_config_*` loading tests remain in `ai_selection`
   (original 10804–10918) and the profile-binding `c1_`, `e1_b`, `e2_n1_`, `e3_n1_` tests
   remain in `provider_config`; moving them would be a reorganisation beyond the split.

### Promotions to the parent (would otherwise cross modules)

`loaded_for`, `state_home`, `nested_model`, `press`, `expand`, `select_section`,
`select_body`, `selected_section_head`, `two_root_model`, `temp_model`, `temp_model_ext`,
`TWO_ROOT_SRC`, `press_ctrl_s`, `press_ctrl_z`, `create_model`, `type_str`, `type_text`,
`plain_row`, `press_shift`, `press_ctrl`, `press_ctrl_shift`, `mouse`, `mouse_down`,
`mouse_drag`, `mouse_up`, `chrome_off_theme`, `set_viewport`, `set_viewport_framed`,
`edit_cursor`, `draw_text`, `scrub_proxy_env`, `ai_stub`, `ai_sse`, `ai_test_config`,
`open_ai`, `open_ai_folded`, `open_ai_view`, `open_ai_with`, `ai_wait_idle`, `ai_notices`,
`ai_answers`, `ai_stub_recording`, `ai_sse_events`, `ai_log_home`, `read_log_events`,
`only_session_dir`, `a7f2_panel`, `a8d_toml`, `a8d_send`, `a6g_ops_home`, `HOME_LOCK`,
`lock_unpoisoned`, `EnvRestore` (+ impl, Drop), `stub_models`, `form_add_provider`,
`a6a_open_panel`, `drag_rows`, `TempAiHome` (+ impl, Drop), `ConfigHome` (+ impl, Drop),
`click_at`, `sse_content`, `stub_read_request`, `ai_stub_drip`, `ai_wait_until`,
`c31_run`, `c31_e2_squash`, `c31_e3_draw`, `c32_settings`, `c32_e1_present`,
`press_question`, `c33b_overlay`, `c33b_overlay_select`, `mouse_event`.
`stub_read_request` and `open_ai_with` are single-module helpers that moved up only
because a promoted helper calls them.

### E0133

Rust Analyzer's 14 E0133 diagnostics are the 14 `std::env::set_var` / `std::env::remove_var`
calls in the file (11 remain in `tests.rs`, 2 in `provider_forms.rs`, 1 in `settings.rs`;
same 14 as HEAD). Both crates are `edition = "2021"`, where those functions are safe, so
`cargo test --lib` and `cargo check --tests` report no E0133 at all — the editor is
presumably resolving against the 2024 edition. Edition and unsafe blocks left untouched.

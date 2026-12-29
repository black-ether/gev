//! Shared panel drawing: the title row, the transcript, the
//! input, the settings/dropdown/suggestion framing and the
//! scrollbar, plus the draw-time text helpers the presentation
//! checks read back. Split out of `ai_panel.rs`; the panel
//! keeps its state and coordination.

use super::*;

/// Whether a definition IS a preset provider
/// (follow-up 4): its name or its endpoint
/// Collapse runs of whitespace to single spaces:
/// a phrase wrapped across rendered rows reads
/// as the phrase a user scanning the wrapped
/// text sees.
pub(super) fn squash_ws(text: &str) -> String {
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
pub(super) fn rendered_area_text(frame: &mut Frame, area: Rect) -> String {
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

impl Model {
    /// The transcript as display lines at `width`: each
    /// line carries the thinking-entry index when it is
    /// a thinking header (the mouse hit test's input).
    pub(super) fn ai_transcript_lines(&self, width: usize) -> Vec<(Option<usize>, Line<'static>)> {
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
                        let paragraphs = ai::reasoning_paragraphs(text);
                        if paragraphs.is_empty() {
                            out.push((
                                None,
                                Line::from(Span::styled("  ".to_string(), thinking_body)),
                            ));
                        }
                        for (index, paragraph) in paragraphs.iter().enumerate() {
                            if index > 0 {
                                out.push((None, Line::from("")));
                            }
                            for seg in render::wrap_text(paragraph, text_w) {
                                out.push((
                                    None,
                                    Line::from(Span::styled(format!("  {seg}"), thinking_body)),
                                ));
                            }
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
    pub(super) fn ai_input_render(&self, width: usize) -> (Vec<Line<'static>>, usize, usize) {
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

    pub(in crate::app) fn draw_ai_scrollbar(&self, frame: &mut Frame, style: Style) {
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

    pub(in crate::app) fn render_ai_panel(&mut self, frame: &mut Frame, rect: Rect) -> Option<(u16, u16)> {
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

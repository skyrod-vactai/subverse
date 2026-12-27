#[allow(unused_imports)]
use crate::*;
use crate::selectable_text::selectable_text;
#[allow(unused_imports)]
use iced::widget::column;

pub(crate) struct FindDocAnchorOffset {
    pub(crate) scroll_widget_id: WidgetId,
    pub(crate) target_widget_id: WidgetId,
    pub(crate) pending_scroll: Option<(Rectangle, Rectangle)>,
    pub(crate) active_scroll: Option<(Rectangle, Rectangle)>,
    pub(crate) found_offset_y: Option<f32>,
}

impl FindDocAnchorOffset {
    pub(crate) fn new(scroll_widget_id: WidgetId, target_widget_id: WidgetId) -> Self {
        Self {
            scroll_widget_id,
            target_widget_id,
            pending_scroll: None,
            active_scroll: None,
            found_offset_y: None,
        }
    }
}

impl Operation<Option<f32>> for FindDocAnchorOffset {
    fn scrollable(
        &mut self,
        _state: &mut dyn operation::Scrollable,
        id: Option<&WidgetId>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _translation: iced::Vector,
    ) {
        if id == Some(&self.scroll_widget_id) {
            self.pending_scroll = Some((bounds, content_bounds));
        }
    }

    fn container(
        &mut self,
        id: Option<&WidgetId>,
        bounds: Rectangle,
        operate_on_children: &mut dyn FnMut(&mut dyn Operation<Option<f32>>),
    ) {
        let entered_scroll = id == Some(&self.scroll_widget_id) && self.pending_scroll.is_some();
        let prev_scroll = if entered_scroll {
            std::mem::replace(&mut self.active_scroll, self.pending_scroll.take())
        } else {
            None
        };

        if id == Some(&self.target_widget_id) {
            if let Some((s_bounds, s_content_bounds)) = self.active_scroll {
                let max_scroll = (s_content_bounds.height - s_bounds.height).max(0.0);
                self.found_offset_y =
                    Some((bounds.y - s_content_bounds.y - 8.0).clamp(0.0, max_scroll));
            }
        }

        operate_on_children(self);

        if entered_scroll {
            self.active_scroll = prev_scroll;
        }
    }

    fn finish(&self) -> operation::Outcome<Option<f32>> {
        operation::Outcome::Some(self.found_offset_y)
    }
}

pub(crate) fn workbench_editor_container_id() -> container::Id {
    container::Id::new("workbench_code_editor")
}

/// Focuses any `Focusable` descendant (such as iced 0.13's `TextEditor`, which has no `.id()`)
/// inside the container with `container_id`, and unfocuses focusables outside it.
pub(crate) struct FocusDescendant {
    container_id: WidgetId,
    inside_target: bool,
}

impl FocusDescendant {
    pub(crate) fn new(container_id: WidgetId) -> Self {
        Self {
            container_id,
            inside_target: false,
        }
    }
}

impl<T> Operation<T> for FocusDescendant {
    fn focusable(&mut self, state: &mut dyn operation::Focusable, _id: Option<&WidgetId>) {
        if self.inside_target {
            state.focus();
        } else {
            state.unfocus();
        }
    }

    fn container(
        &mut self,
        id: Option<&WidgetId>,
        _bounds: Rectangle,
        operate_on_children: &mut dyn FnMut(&mut dyn Operation<T>),
    ) {
        let entered = id == Some(&self.container_id);
        let prev = self.inside_target;
        if entered {
            self.inside_target = true;
        }
        operate_on_children(self);
        self.inside_target = prev;
    }
}

pub(crate) fn clamp_char_boundary(s: &str, byte_idx: usize) -> usize {
    let mut i = byte_idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(crate) fn draft_before_cursor(editor: &text_editor::Content) -> String {
    let (line_idx, col_bytes) = editor.cursor_position();
    let mut out = String::new();
    for i in 0..=line_idx {
        let Some(line_str) = editor.line(i) else {
            break;
        };
        if i < line_idx {
            out.push_str(&line_str);
            out.push('\n');
        } else {
            let safe = clamp_char_boundary(&line_str, col_bytes);
            out.push_str(&line_str[..safe]);
        }
    }
    out
}

pub(crate) fn char_after_cursor(editor: &text_editor::Content) -> Option<char> {
    let (line_idx, col_bytes) = editor.cursor_position();
    let line_str = editor.line(line_idx)?;
    let safe = clamp_char_boundary(&line_str, col_bytes);
    line_str[safe..].chars().next()
}

pub(crate) fn slim_scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(6)
        .scroller_width(6)
        .spacing(4)
}

fn word_detail_text<'a>(
    content: impl iced::widget::text::IntoFragment<'a>,
    size: u16,
    font: Option<Font>,
    color: Color,
    selectable: bool,
) -> Element<'a, Message> {
    if selectable {
        let mut t = selectable_text(content).size(size).color(color);
        if let Some(f) = font {
            t = t.font(f);
        }
        t.into()
    } else {
        let mut t = text(content).size(size).color(color);
        if let Some(f) = font {
            t = t.font(f);
        }
        t.into()
    }
}

pub(crate) fn append_word_details_to_col<'a>(
    mut col: Column<'a, Message>,
    spec_summary: &'a str,
    slot_checks: &'a [subverse_core::SpecSlotCheck],
    doc: Option<&'a String>,
    examples: &'a [subverse_core::WordExample],
    dark: bool,
    selectable: bool,
) -> Column<'a, Message> {
    let p = Palette::for_theme(dark);
    if !spec_summary.is_empty() {
        col = col.push(word_detail_text(
            spec_summary,
            12,
            Some(Font::MONOSPACE),
            p.accent,
            selectable,
        ));
    }

    if !slot_checks.is_empty() {
        let mut checks_col = column![].spacing(2);
        for sc in slot_checks {
            let slot_lbl = if sc.slot_index == 0 {
                "ToS".to_string()
            } else {
                format!("#{}", sc.slot_index)
            };
            let actual = sc.actual_type.as_deref().unwrap_or("<empty>");
            let param = sc
                .param_name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default();
            let mark = if sc.matches { "✓" } else { "✗" };
            checks_col = checks_col.push(word_detail_text(
                format!(
                    "{mark} {slot_lbl}: {actual}  vs  {}{param}",
                    sc.expected_type
                ),
                11,
                Some(Font::MONOSPACE),
                if sc.matches { p.ok } else { p.danger },
                selectable,
            ));
        }
        col = col.push(checks_col);
    }

    if let Some(doc_str) = doc {
        let trimmed = doc_str.trim();
        if !trimmed.is_empty() {
            col = col.push(word_detail_text(
                trimmed,
                12,
                None,
                p.text_primary,
                selectable,
            ));
        }
    }

    if !examples.is_empty() {
        let mut ex_col = column![word_detail_text(
            "Examples:",
            11,
            Some(Font::MONOSPACE),
            p.text_muted,
            selectable,
        )]
        .spacing(2);
        for ex in examples.iter().take(3) {
            let mut ex_row = row![word_detail_text(
                format!("{}  =>  {}", ex.code, ex.expected),
                11,
                Some(Font::MONOSPACE),
                p.text_primary,
                selectable,
            )]
            .spacing(6);
            if let Some(ref desc) = ex.description {
                ex_row = ex_row.push(word_detail_text(
                    format!("· {desc}"),
                    11,
                    None,
                    p.text_muted,
                    selectable,
                ));
            }
            ex_col = ex_col.push(ex_row);
        }
        col = col.push(ex_col);
    }

    col
}

pub(crate) fn build_word_rich_tooltip<'a>(sw: &'a SuggestedWord, dark: bool) -> Element<'a, Message> {
    let p = Palette::for_theme(dark);
    let is_pure_emoji = !sw.word.is_ascii() && !sw.word.chars().any(|c| c.is_ascii_alphanumeric());
    let header_col = column![row![
        text(sw.word.as_str())
            .size(if is_pure_emoji { 18 } else { 14 })
            .font(if is_pure_emoji {
                EMOJI_FONT
            } else {
                Font::MONOSPACE
            })
            .color(p.text_primary),
        text(format!("[{}]", sw.module))
            .size(11)
            .font(Font::MONOSPACE)
            .color(if sw.is_peer_word {
                p.peer_accent
            } else {
                p.text_muted
            }),
    ]
    .spacing(8)
    .align_y(Alignment::Center)]
    .spacing(4);

    append_word_details_to_col(
        header_col,
        sw.spec_summary.as_str(),
        &sw.slot_checks,
        sw.doc.as_ref(),
        &sw.examples,
        dark,
        false,
    )
    .into()
}

pub(crate) fn build_completion_rich_tooltip<'a>(c: &'a WordCompletion, dark: bool) -> Element<'a, Message> {
    let p = Palette::for_theme(dark);
    let is_pure_emoji = !c.word.is_ascii() && !c.word.chars().any(|ch| ch.is_ascii_alphanumeric());
    let mut title_row = row![text(c.word.as_str())
        .size(if is_pure_emoji { 18 } else { 14 })
        .font(if is_pure_emoji {
            EMOJI_FONT
        } else {
            Font::MONOSPACE
        })
        .color(p.text_primary)]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(ref alias) = c.matched_alias {
        title_row = title_row.push(
            text(format!("· {alias}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted),
        );
    }
    title_row = title_row.push(
        text(format!("[{}]", c.module))
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted),
    );

    let mut tip_col = append_word_details_to_col(
        column![title_row].spacing(4),
        c.spec_summary.as_str(),
        &c.slot_checks,
        c.doc.as_ref(),
        &c.examples,
        dark,
        false,
    );
    if !c.fits_stack && !c.bridges.is_empty() {
        let mut br_col = column![text("Stack bridges:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.warn)]
        .spacing(2);
        for b in &c.bridges {
            br_col = br_col.push(
                text(format!("{}  ·  {}", b.code, b.explanation))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.accent),
            );
        }
        tip_col = tip_col.push(br_col);
    }
    tip_col.into()
}

pub(crate) fn render_word_chip<'a>(
    sw: &'a SuggestedWord,
    is_inspected: bool,
    dark: bool,
) -> Element<'a, Message> {
    let is_pure_emoji = !sw.word.chars().any(|c| c.is_ascii_alphanumeric());
    let (btn_body, pad): (Element<'a, Message>, [u16; 2]) = if is_pure_emoji {
        (
            text(sw.word.as_str()).size(17).font(EMOJI_FONT).into(),
            [4, 9],
        )
    } else {
        (
            text(sw.word.as_str())
                .size(13)
                .font(Font::MONOSPACE)
                .into(),
            [5, 10],
        )
    };
    let btn = if sw.is_peer_word {
        button(btn_body)
            .padding(pad)
            .style(peer_word_button(dark, sw.is_primary || is_inspected, 7.0))
            .on_press(Message::ChipWordClicked(sw.word.clone()))
    } else {
        button(btn_body)
            .padding(pad)
            .style(subtle_button(dark, sw.is_primary || is_inspected, 7.0))
            .on_press(Message::ChipWordClicked(sw.word.clone()))
    };
    with_rich_tooltip(
        mouse_area(btn).on_right_press(Message::InspectWord(sw.word.clone())),
        build_word_rich_tooltip(sw, dark),
        dark,
    )
}

pub(crate) fn can_drag_put_into(src: &StackPill, dst: &StackPill) -> Result<(), &'static str> {
    if !dst.is_container {
        return if dst.is_append_only {
            Err("Read-only stream/pipe cannot receive items")
        } else {
            Err("Target is not a receptacle")
        };
    }
    if dst.is_append_only && !src.can_send_to_weave {
        return Err("Local pipe cannot be put into a stream or pipe");
    }
    Ok(())
}


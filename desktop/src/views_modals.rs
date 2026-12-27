#[allow(unused_imports)]
use crate::*;
use crate::selectable_text::selectable_text;
#[allow(unused_imports)]
use iced::widget::column;

impl SubverseDesktop {
    pub(crate) fn view_doc_composer_modal<'a>(&'a self, comp: &'a DocComposerState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let header = row![
            text("📝").size(16).font(EMOJI_FONT),
            text("Markdown Document Composer").size(15).color(p.text_primary),
            horizontal_space(),
            button(
                text(if comp.split_preview {
                    "Split Preview ✓"
                } else {
                    "Split Preview"
                })
                .size(12),
            )
            .padding([4, 10])
            .style(subtle_button(dark, comp.split_preview, 6.0))
            .on_press(Message::DocComposerTogglePreview),
            button(text("Cancel").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseDocComposer),
            button(text("Save -> Stack (ToS)").size(12))
                .padding([5, 12])
                .style(primary_button(dark, 7.0))
                .on_press(Message::SaveDocumentToStack),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut col = column![header, horizontal_rule(1)].spacing(8);

        if let Some(ref err) = comp.error {
            col = col.push(
                container(selectable_text(err.as_str()).size(12).color(p.danger))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
            );
        }

        col = col.push(
            row![
                text_input("Document title…", &comp.title)
                    .size(14)
                    .on_input(Message::DocComposerTitleChanged)
                    .width(Length::FillPortion(2)),
                text_input("Optional summary / excerpt…", &comp.summary)
                    .size(13)
                    .on_input(Message::DocComposerSummaryChanged)
                    .width(Length::FillPortion(3)),
            ]
            .spacing(8),
        );

        let toolbar_snippets = [
            ("# H1", "# "),
            ("## H2", "## "),
            ("**B**", "**bold**"),
            ("*I*", "*italic*"),
            ("`Code`", "`code`"),
            ("> Quote", "> "),
            ("- List", "- "),
            ("--- Rule", "\n---\n"),
        ];
        let mut toolbar = row![text("Format:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted)]
        .spacing(5)
        .align_y(Alignment::Center);
        for (lbl, snip) in toolbar_snippets {
            toolbar = toolbar.push(
                button(text(lbl).size(11).font(Font::MONOSPACE))
                    .padding([3, 7])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::DocComposerInsertSnippet(snip.to_string())),
            );
        }
        col = col.push(toolbar);

        let mut stack_inserts = row![text("Insert from Stack:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted)]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut any_insert = false;
        for pill in &self.stack {
            if let Some(snippet) = self.node.stack_slot_markdown_snippet(pill.index) {
                any_insert = true;
                stack_inserts = stack_inserts.push(
                    button(
                        text(format!("+ #{} {}", pill.index, format_pill_colon_label(pill)))
                            .size(11),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::DocComposerInsertSnippet(format!("\n{snippet}\n"))),
                );
            }
        }
        if any_insert {
            col = col.push(
                scrollable(stack_inserts)
                    .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                    .width(Length::Fill),
            );
        }

        let editor_pane: Element<'a, Message> = container(
            text_editor(&comp.body)
                .placeholder(
                    "Write Markdown here… Use ![Caption](subverse:<id>) for embeds and [Title](subverse:<id>) for citations.",
                )
                .font(Font::MONOSPACE)
                .size(14)
                .height(Length::Fill)
                .on_action(Message::DocComposerEditorAction),
        )
        .padding(8)
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .style(chip_box(dark, 8.0))
        .into();

        let body_area: Element<'a, Message> = if comp.split_preview {
            let preview_el: Element<'a, Message> = if let Some(ref ptree) = comp.preview_tree {
                let ctx = self.ui_render_ctx(true, DocScope::ComposerPreview);
                render_ui_tree(ptree, &ctx).map(Message::UiTreeAction)
            } else {
                text("Start typing Markdown to see live preview…")
                    .size(12)
                    .color(p.text_muted)
                    .into()
            };
            let preview_pane = container(
                scrollable(container(preview_el).padding(8).width(Length::Fill))
                    .id(DocScope::ComposerPreview.scrollable_id())
                    .height(Length::Fill),
            )
            .padding(6)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(chip_box(dark, 8.0));

            row![editor_pane, preview_pane]
                .spacing(10)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            editor_pane
        };

        col = col.push(body_area);

        container(col.width(Length::Fill).height(Length::Fill))
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    pub(crate) fn view_doc_reader_modal<'a>(&'a self, dr: &'a DocReaderState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let mut header = row![
            text("📖").size(16).font(EMOJI_FONT),
            selectable_text(dr.relations.target_title.as_str())
                .size(15)
                .color(p.text_primary),
            horizontal_space(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if !dr.history.is_empty() {
            header = header.push(
                button(text("← Back").size(12))
                    .padding([4, 10])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::DocReaderBack),
            );
        }

        let respond_handle = dr
            .item_handle
            .clone()
            .or_else(|| {
                dr.tree
                    .nodes
                    .get(dr.tree.root as usize)
                    .and_then(|n| n.item_handle.clone())
            })
            .unwrap_or_else(|| dr.doc_id.clone());
        header = header.push(
            button(text("↩ Respond").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::UiTreeAction(UiAction::StartRespond {
                    item_handle: respond_handle,
                    summary: dr.relations.target_title.clone(),
                })),
        );
        header = header.push(
            button(text("✕ Close (Esc)").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseDocReader),
        );

        let expanded_ctx = self.ui_render_ctx(true, DocScope::Reader);
        let compact_ctx = self.ui_render_ctx(false, DocScope::Reader);
        let mut body = column![render_ui_tree(&dr.tree, &expanded_ctx).map(Message::UiTreeAction)]
            .spacing(12)
            .width(Length::Fill);

        body = body.push(horizontal_rule(1));
        body = body.push(
            selectable_text(format!("💬 Responses ({})", dr.relations.responses.len()))
                .size(14)
                .color(p.text_primary),
        );
        if dr.relations.responses.is_empty() {
            body = body.push(
                selectable_text(
                    "No responses yet — click ↩ Respond to reply with text, voice note, or document.",
                )
                .size(12)
                .color(p.text_muted),
            );
        } else {
            for r in &dr.relations.responses {
                body = body.push(render_ui_tree(&r.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        if !dr.relations.cited_by.is_empty() {
            body = body.push(horizontal_rule(1));
            body = body.push(
                selectable_text(format!("🔗 Cited by ({})", dr.relations.cited_by.len()))
                    .size(14)
                    .color(p.text_primary),
            );
            for c in &dr.relations.cited_by {
                body = body.push(render_ui_tree(&c.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        container(
            column![
                header,
                horizontal_rule(1),
                scrollable(container(body).padding([4, 12]).width(Length::Fill))
                    .id(DocScope::Reader.scrollable_id())
                    .height(Length::Fill),
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_box(dark, true, 12.0))
        .into()
    }

    pub(crate) fn view_relations_modal<'a>(&'a self, rm: &'a RelationsModalState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let compact_ctx = self.ui_render_ctx(false, DocScope::WeaveFeed);

        let header = row![
            text("💬").size(16).font(EMOJI_FONT),
            selectable_text(format!(
                "Thread & Citations — {}",
                rm.view.target_title
            ))
            .size(15)
            .color(p.text_primary),
            horizontal_space(),
            button(text("✕ Close (Esc)").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseRelationsModal),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut body = column![].spacing(10).width(Length::Fill);
        if let Some(ref target_tree) = rm.target_tree {
            body = body.push(render_ui_tree(target_tree, &compact_ctx).map(Message::UiTreeAction));
            body = body.push(horizontal_rule(1));
        }

        body = body.push(
            selectable_text(format!("💬 Responses ({})", rm.view.responses.len()))
                .size(13)
                .color(p.text_primary),
        );
        if rm.view.responses.is_empty() {
            body = body.push(
                selectable_text("No responses recorded yet.")
                    .size(12)
                    .color(p.text_muted),
            );
        } else {
            for r in &rm.view.responses {
                body = body.push(render_ui_tree(&r.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        if !rm.view.cited_by.is_empty() {
            body = body.push(horizontal_rule(1));
            body = body.push(
                selectable_text(format!("🔗 Cited by ({})", rm.view.cited_by.len()))
                    .size(13)
                    .color(p.text_primary),
            );
            for c in &rm.view.cited_by {
                body = body.push(render_ui_tree(&c.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        container(
            column![
                header,
                horizontal_rule(1),
                scrollable(container(body).padding([4, 8]).width(Length::Fill))
                    .height(Length::Fill),
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .padding(14)
        .max_width(820.0)
        .max_height(640.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_box(dark, true, 12.0))
        .into()
    }

    pub(crate) fn view_response_modal<'a>(&self, draft: &'a ResponseDraftState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let header = row![
            selectable_text(format!("↩ Respond to: {}", draft.target_summary))
                .size(15)
                .color(p.text_primary),
            horizontal_space(),
            button(text("✕ Cancel").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CancelResponseDraft),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let dest_chips: Vec<Element<'a, Message>> = draft
            .targets
            .iter()
            .enumerate()
            .map(|(idx, opt)| {
                let selected = idx == draft.selected_idx;
                button(text(opt.label.as_str()).size(12))
                    .padding([4, 10])
                    .style(subtle_button(dark, selected, 6.0))
                    .on_press(Message::SelectResponseTarget(idx))
                    .into()
            })
            .collect();
        let dest_row = Row::with_children(dest_chips)
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap();

        let mut col = column![
            header,
            horizontal_rule(1),
            text("Publish destination:").size(12).color(p.text_muted),
            dest_row,
            row![
                text_input("Write a text response…", &draft.text)
                    .size(13)
                    .on_input(Message::ResponseDraftChanged)
                    .on_submit(Message::SubmitTextResponse)
                    .width(Length::Fill),
                button(text("Send Text Response").size(12))
                    .padding([6, 12])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::SubmitTextResponse),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if let Some(tos) = self.stack.first().filter(|sp| sp.can_send_to_weave) {
            col = col.push(
                button(
                    text(format!(
                        "Attach & Send Stack #0 ({}) as Response",
                        format_pill_colon_label(tos)
                    ))
                    .size(12),
                )
                .padding([6, 12])
                .style(subtle_button(dark, true, 7.0))
                .on_press(Message::SubmitStackTosResponse),
            );
        }

        if let Some(ref err) = draft.error {
            col = col.push(selectable_text(err.as_str()).size(12).color(p.danger));
        }

        container(col)
            .padding(16)
            .max_width(700.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

}

pub(crate) fn modal_backdrop<'a>(
    base: Element<'a, Message>,
    card: impl Into<Element<'a, Message>>,
    pad: u16,
) -> Element<'a, Message> {
    let backdrop = container(card)
        .padding(pad)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
            ..Default::default()
        });
    stack![base, opaque(backdrop)]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}


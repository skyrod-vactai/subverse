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
        let is_responding_to_doc = self
            .response_draft
            .as_ref()
            .is_some_and(|d| d.target_handle == respond_handle);
        header = header.push(
            button(text("↩ Respond").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, is_responding_to_doc, 6.0))
                .on_press(Message::UiTreeAction(UiAction::StartRespond {
                    item_handle: respond_handle.clone(),
                    summary: dr.relations.target_title.clone(),
                })),
        );
        header = header.push(
            button(text("✕ Close (Esc)").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseDocReader),
        );

        let mut expanded_ctx = self.ui_render_ctx(true, DocScope::Reader);
        expanded_ctx.suppress_inline_respond_for = Some(respond_handle.clone());
        let mut child_ctx = self.ui_render_ctx(false, DocScope::Reader);
        child_ctx.suppress_inline_respond_for = Some(respond_handle.clone());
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
                body = body.push(render_ui_tree(&r.content, &child_ctx).map(Message::UiTreeAction));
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
                body = body.push(render_ui_tree(&c.content, &child_ctx).map(Message::UiTreeAction));
            }
        }

        let bottom_ctx = self.ui_render_ctx(false, DocScope::Reader);
        let mut modal_col = column![
            header,
            horizontal_rule(1),
            scrollable(container(body).padding([4, 12]).width(Length::Fill))
                .id(DocScope::Reader.scrollable_id())
                .height(Length::Fill),
        ]
        .spacing(10)
        .width(Length::Fill)
        .height(Length::Fill);
        if let Some(reply_box) =
            crate::ui_tree::inline_respond_box(&respond_handle, &bottom_ctx)
        {
            modal_col = modal_col
                .push(horizontal_rule(1))
                .push(reply_box.map(Message::UiTreeAction));
        }

        container(modal_col)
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

    pub(crate) fn view_location_permission_modal<'a>(&'a self) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let body = column![
            row![
                text("📍").size(18).font(EMOJI_FONT),
                text("Allow System Location Access?").size(15).color(p.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            horizontal_rule(1),
            selectable_text(
                "A kcats command or location share requested `node [os location]`. Your coordinates remain private on this device unless you explicitly share a Location stream into a conversation."
            )
            .size(13)
            .color(p.text_muted),
            row![
                button(text("Deny").size(12))
                    .padding([6, 12])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::AnswerLocationPermission(
                        DesktopLocationDecision::Deny
                    )),
                horizontal_space(),
                button(text("Allow This Session").size(12))
                    .padding([6, 12])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::AnswerLocationPermission(
                        DesktopLocationDecision::AllowSession
                    )),
                button(text("Always Allow").size(12))
                    .padding([6, 14])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::AnswerLocationPermission(
                        DesktopLocationDecision::AllowAlways
                    )),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12);

        container(body)
            .padding(16)
            .max_width(480.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    pub(crate) fn view_location_share_modal<'a>(
        &'a self,
        modal: &'a LocationShareModalState,
    ) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let dest_label = match modal.send_to_weave.as_deref() {
            Some(wid) => {
                let title = self
                    .weaves
                    .iter()
                    .find(|w| w.weave_id == wid)
                    .map(|w| w.title.as_str())
                    .unwrap_or(wid);
                format!("Send to {title}")
            }
            None => "Push onto Stack (ToS)".to_string(),
        };

        let header = row![
            text("📍").size(16).font(EMOJI_FONT),
            text(format!("Share Location · {dest_label}"))
                .size(15)
                .color(p.text_primary),
            horizontal_space(),
            button(text("Close").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseLocationShareModal),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut col = column![header, horizontal_rule(1)].spacing(10);

        if let Some(ref err) = modal.error {
            col = col.push(
                container(selectable_text(err.as_str()).size(12).color(p.danger))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
            );
        }

        if modal.busy {
            col = col.push(
                container(
                    selectable_text("⏳ Acquiring initial location fix from the system…")
                        .size(13)
                        .color(p.text_primary),
                )
                .padding([10, 12])
                .width(Length::Fill)
                .style(chip_box(dark, 7.0)),
            );
        } else {
            col = col.push(
                selectable_text(
                    "Live location creates an encrypted stream that updates automatically and closes itself at expiration."
                )
                .size(12)
                .color(p.text_muted),
            );

            let presets: [(&str, u64); 4] = [
                ("📍 Current Location (Snapshot)", 0),
                ("🟢 Live · 15 min", 15 * 60_000),
                ("🟢 Live · 1 hour", 60 * 60_000),
                ("🟢 Live · 8 hours", 8 * 3_600_000),
            ];
            let mut preset_row = row![].spacing(8);
            for (lbl, dur_ms) in presets {
                let btn = if dur_ms == 0 {
                    button(text(lbl).size(12))
                        .padding([7, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::StartLocationShare {
                            duration_ms: dur_ms,
                        })
                } else {
                    button(text(lbl).size(12))
                        .padding([7, 12])
                        .style(primary_button(dark, 7.0))
                        .on_press(Message::StartLocationShare {
                            duration_ms: dur_ms,
                        })
                };
                preset_row = preset_row.push(btn);
            }
            col = col.push(preset_row.wrap());

            let custom_row = row![
                selectable_text("Custom live duration (minutes):")
                    .size(12)
                    .color(p.text_muted),
                text_input("30", &modal.custom_minutes)
                    .size(12)
                    .width(Length::Fixed(80.0))
                    .on_input(Message::LocationCustomMinutesChanged)
                    .on_submit(Message::StartCustomLocationShare),
                button(text("Start Custom Live Share").size(12))
                    .padding([6, 12])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::StartCustomLocationShare),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            col = col.push(custom_row);
        }

        if !self.active_location_shares.is_empty() {
            col = col.push(horizontal_rule(1));
            col = col.push(
                row![
                    selectable_text(format!(
                        "🟢 Active Live Shares ({})",
                        self.active_location_shares.len()
                    ))
                    .size(13)
                    .color(p.ok),
                    horizontal_space(),
                    button(text("⏹ Stop All").size(11))
                        .padding([4, 10])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::StopLocationShare(None)),
                ]
                .align_y(Alignment::Center),
            );
            for sh in &self.active_location_shares {
                let until_disp = subverse_core::timezone::format_epoch_ms(sh.expires_at_ms);
                col = col.push(
                    container(
                        row![
                            selectable_text(format!(
                                "{} · {} pts · until {until_disp}",
                                sh.title, sh.point_count
                            ))
                            .size(12)
                            .color(p.text_primary),
                            horizontal_space(),
                            button(text("⏹ Stop").size(11))
                                .padding([3, 9])
                                .style(subtle_button(dark, false, 6.0))
                                .on_press(Message::StopLocationShare(Some(sh.stream_id.clone()))),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
                );
            }
        }

        container(col)
            .padding(16)
            .max_width(540.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }
}

pub(crate) fn modal_backdrop_layer<'a>(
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
    opaque(backdrop).into()
}


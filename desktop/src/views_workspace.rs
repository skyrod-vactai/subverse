#[allow(unused_imports)]
use crate::*;
use crate::selectable_text::selectable_text;
#[allow(unused_imports)]
use iced::widget::column;

pub(crate) fn should_show_scope_nav_bar(scope: &subverse_core::WeaveScopeView) -> bool {
    scope.focus_id.is_some() || scope.branch_on_input
}

impl SubverseDesktop {
    pub(crate) fn view_stack_inspector_canvas(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let Some(ref tree) = self.inspected_tree else {
            return container(
                column![
                    selectable_text("Stack Inspector").size(16).color(p.text_primary),
                    selectable_text(format!(
                        "Stack is empty. {} core graph_node schemas are loaded in local subverse.db.",
                        self.schemas.len()
                    ))
                    .size(13)
                    .color(p.text_muted),
                    row![
                        with_tooltip(
                            button(text("schemas").size(12).font(Font::MONOSPACE))
                                .padding([6, 12])
                                .style(subtle_button(dark, false, 7.0))
                                .on_press(Message::RunWord(KC_QUERY_SCHEMAS.to_string())),
                            KC_QUERY_SCHEMAS,
                            dark,
                        ),
                        with_tooltip(
                            button(text("photos").size(12).font(Font::MONOSPACE))
                                .padding([6, 12])
                                .style(subtle_button(dark, false, 7.0))
                                .on_press(Message::RunWord(KC_QUERY_PHOTOS.to_string())),
                            KC_QUERY_PHOTOS,
                            dark,
                        ),
                        with_tooltip(
                            button(text("identity").size(12).font(Font::MONOSPACE))
                                .padding([6, 12])
                                .style(subtle_button(dark, false, 7.0))
                                .on_press(Message::RunWord(KC_INSPECT_IDENTITY.to_string())),
                            KC_INSPECT_IDENTITY,
                            dark,
                        ),
                        button(text("peers").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("peers".to_string())),
                        button(text("platform").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("platform".to_string())),
                        button(
                            row![
                                text("📝").size(14).font(EMOJI_FONT),
                                text("New Doc").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::OpenDocComposer),
                        button(
                            row![
                                text(if self.voice_recorder.is_some() {
                                    "⏹"
                                } else {
                                    "🎙️"
                                })
                                .size(14)
                                .font(EMOJI_FONT),
                                text(if self.voice_recorder.is_some() {
                                    "Stop Voice"
                                } else {
                                    "Voice Note"
                                })
                                .size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, self.voice_recorder.is_some(), 7.0))
                        .on_press(if self.voice_recorder.is_some() {
                            Message::StopVoiceRecording
                        } else {
                            Message::StartVoiceRecording
                        }),
                        button(
                            row![
                                text("🖼️").size(14).font(EMOJI_FONT),
                                text("Import Image").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::PickImageFile {
                            send_to_weave: None
                        }),
                        button(
                            row![
                                text("📎").size(14).font(EMOJI_FONT),
                                text("Attach File").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::PickAnyFile {
                            send_to_weave: None
                        }),
                        button(
                            row![
                                text("📍").size(14).font(EMOJI_FONT),
                                text("Location").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, !self.active_location_shares.is_empty(), 7.0))
                        .on_press(Message::OpenLocationShareModal {
                            send_to_weave: None
                        }),
                    ]
                    .spacing(8)
                    .wrap(),
                ]
                .spacing(12),
            )
            .padding(20)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        };

        let slot_pill = self.stack.get(self.selected_slot as usize);
        let slot_title_el: Element<'_, Message> = match slot_pill {
            Some(sp) => {
                let prefix = if sp.index == 0 {
                    "ToS #0".to_string()
                } else if sp.index == 1 {
                    "NoS #1".to_string()
                } else {
                    format!("Slot #{}", sp.index)
                };
                if is_empty_list_pill(sp) {
                    row![
                        selectable_text(format!("{prefix} ·"))
                            .size(14)
                            .font(Font::MONOSPACE)
                            .color(p.accent),
                        text("🔳").size(14).font(EMOJI_FONT),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into()
                } else {
                    selectable_text(format!("{prefix} · {} ({})", sp.type_name, sp.summary))
                        .size(14)
                        .font(Font::MONOSPACE)
                        .color(p.accent)
                        .into()
                }
            }
            None => selectable_text(format!("Slot #{}", self.selected_slot))
                .size(14)
                .font(Font::MONOSPACE)
                .color(p.accent)
                .into(),
        };

        let mut header_actions = row![].spacing(6).align_y(Alignment::Center);
        if self.stack.len() >= 2 {
            header_actions = header_actions.push(with_tooltip(
                button(
                    row![
                        text("🔀").size(14).font(EMOJI_FONT),
                        text("Swap #0/#1").size(11).font(Font::MONOSPACE),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([4, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::SwapTopTwo),
                "Swap ToS (#0) and #1",
                dark,
            ));
        }
        header_actions = header_actions.push(with_tooltip(
            button(
                row![
                    text("🗑️").size(14).font(EMOJI_FONT),
                    text("Drop Slot").size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 9])
            .style(subtle_button(dark, false, 6.0))
            .on_press(Message::DropStackSlot(self.selected_slot)),
            "Drop selected stack slot",
            dark,
        ));

        let header = row![slot_title_el, horizontal_space(), header_actions]
            .align_y(Alignment::Center);

        let ctx = self.ui_render_ctx(true, DocScope::Inspector);
        let rendered = render_ui_tree(tree, &ctx).map(Message::UiTreeAction);

        let is_container_slot = slot_pill.is_some_and(|sp| sp.is_container);
        let active_drag_pill = self
            .stack_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| self.stack.get(d.slot as usize));
        let show_drop_banner =
            is_container_slot && active_drag_pill.is_some_and(|dp| dp.index != self.selected_slot);
        let is_drop_hovered =
            show_drop_banner && self.stack_slot_drop_target == Some(self.selected_slot);

        let mut inspector_top = column![header, horizontal_rule(1)]
            .spacing(8)
            .width(Length::Fill);

        if show_drop_banner {
            if let (Some(drag_pill), Some(dst_pill)) = (active_drag_pill, slot_pill) {
                let drop_check = can_drag_put_into(drag_pill, dst_pill);
                let (banner_text, banner_color) = match drop_check {
                    Err(msg) => (msg.to_string(), p.warn),
                    Ok(()) if is_drop_hovered => (
                        format!(
                            "Release to put Stack #{} ({}) into {}",
                            drag_pill.index,
                            format_pill_colon_label(drag_pill),
                            format_pill_paren_label(dst_pill)
                        ),
                        p.ok,
                    ),
                    Ok(()) => (
                        format!(
                            "Drop Stack #{} ({}) here to put into {}",
                            drag_pill.index,
                            format_pill_colon_label(drag_pill),
                            format_pill_paren_label(dst_pill)
                        ),
                        p.accent,
                    ),
                };
                inspector_top = inspector_top.push(
                    container(text(banner_text).size(12).color(banner_color))
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(chip_box(dark, 6.0)),
                );
            }
        }

        let inspector_col = column![
            inspector_top,
            scrollable(container(rendered).padding([4, 6]).width(Length::Fill))
                .id(DocScope::Inspector.scrollable_id())
                .height(Length::Fill),
        ]
        .spacing(8)
        .height(Length::Fill);

        let inspector_box = if show_drop_banner {
            container(inspector_col)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(drop_target_box(dark, is_drop_hovered))
        } else {
            container(inspector_col)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
        };

        let mut inspector_area = mouse_area(inspector_box);
        if is_container_slot {
            inspector_area = inspector_area
                .on_enter(Message::StackSlotDropTargetEnter(self.selected_slot))
                .on_exit(Message::StackSlotDropTargetExit(self.selected_slot));
        }
        inspector_area.into()
    }

    pub(crate) fn view_weave_and_inspector(&self, wid: &str) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let summary_opt = self.weaves.iter().find(|w| w.weave_id == wid);
        let title_el: Element<'_, Message> = if let Some(w) = summary_opt {
            let header_avatar: Element<'_, Message> =
                if let Some(ref peer_root) = w.peer_root_address {
                    visual_hash::visual_hash_badge(
                        peer_root,
                        &format!("{} Root ID", w.title),
                        26.0,
                        dark,
                        Message::IdBadge,
                    )
                } else {
                    text(w.avatar_glyph.as_str()).size(17).font(EMOJI_FONT).into()
                };
            row![
                header_avatar,
                selectable_text(w.title.as_str()).size(15).color(p.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        } else {
            selectable_text(wid.to_string())
                .size(15)
                .color(p.text_primary)
                .into()
        };
        let has_local_input = summary_opt.map(|w| w.has_local_input).unwrap_or(false);
        let writable_by_active = self
            .active_weave_persona_status
            .as_ref()
            .filter(|st| st.weave_id == wid)
            .map(|st| st.writable_by_active)
            .unwrap_or(true);
        let allow_local_write = has_local_input && writable_by_active;
        let io_badge = summary_opt
            .map(|w| {
                if matches!(w.battery_id.as_deref(), Some("contacts" | "calendar")) {
                    "⚙️ Background Sync".to_string()
                } else if !w.has_local_input && w.source_count == 0 && w.output_count == 0 {
                    "👁 Automatic View".to_string()
                } else {
                    format!("{} in · {} out", w.source_count, w.output_count)
                }
            })
            .unwrap_or_default();
        let has_program = self
            .node
            .inspect_weave_program(wid.to_string())
            .is_some();

        let mut header_actions = row![].spacing(6).align_y(Alignment::Center);
        if let Some(ref prov) = self.active_provenance {
            let prov_txt = if prov.is_self_introduced {
                "🤝 Self-introduced".to_string()
            } else if let Some(ref by) = prov.introduced_by_name {
                format!("🔗 via {by}")
            } else {
                "🤝 Trusted".to_string()
            };
            header_actions = header_actions.push(
                container(selectable_text(prov_txt).size(11).color(p.ok))
                    .padding([2, 7])
                    .style(chip_box(dark, 6.0)),
            );
            header_actions = header_actions.push(
                row![
                    text("Intros:").size(11).color(p.text_muted),
                    view_intro_policy_picker(
                        prov.intro_policy,
                        dark,
                        true,
                        Message::SetContactIntroPolicy,
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
            header_actions = header_actions.push(
                button(text("👤 Profile").size(11))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::OpenIdentityProfile(prov.address.clone())),
            );
            header_actions = header_actions.push(
                button(text("🔗 Introduce…").size(11))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::OpenBrokerIntroModal(Some(prov.address.clone()))),
            );
        }
        if !io_badge.is_empty() {
            header_actions = header_actions.push(
                container(
                    selectable_text(io_badge)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                )
                .padding([2, 6])
                .style(chip_box(dark, 6.0)),
            );
        }
        if has_program {
            header_actions = header_actions.push(
                button(text("↳ Inspect Program").size(11).font(Font::MONOSPACE))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::InspectWeaveProgram),
            );
        }
        if allow_local_write {
            header_actions = header_actions.push(
                button(text("+ Push weave-pipe").size(11).font(Font::MONOSPACE))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PushWeavePipe),
            );
        }
        let docs_expanded = self.expanded_doc_weaves.contains(wid);
        header_actions = header_actions.push(with_tooltip(
            button(
                text(if docs_expanded {
                    "🗂️ Cards"
                } else {
                    "📖 Full Posts"
                })
                .size(11),
            )
            .padding([4, 9])
            .style(subtle_button(dark, docs_expanded, 6.0))
            .on_press(Message::ToggleWeaveDocExpand(wid.to_string())),
            "Toggle compact article cards vs. inline full Markdown blog posts",
            dark,
        ));
        if wid != "workspace" {
            if let Some(w) = summary_opt {
                let (badge_glyph, badge_txt) = if w.is_muted {
                    ("🔕", "[silent]".to_string())
                } else if !w.notify_inherited {
                    ("⚡", w.notify_predicate.clone())
                } else {
                    ("🔔", w.notify_predicate.clone())
                };
                header_actions = header_actions.push(with_tooltip(
                    button(
                        row![
                            text(badge_glyph).size(13).font(EMOJI_FONT),
                            text(badge_txt).size(11).font(Font::MONOSPACE),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::EditWeaveNotifyPolicy),
                    "Load weave notification predicate into Workbench editor",
                    dark,
                ));
            }
        }
        if let Some(w) = summary_opt {
            if w.is_deletable {
                if !w.is_running {
                    let stopped_lbl = if w.is_paused {
                        "⏸ Paused"
                    } else {
                        "⏸ Stopped"
                    };
                    header_actions = header_actions.push(
                        container(text(stopped_lbl).size(11).color(p.warn))
                            .padding([3, 7])
                            .style(chip_box(dark, 6.0)),
                    );
                    header_actions = header_actions.push(
                        button(text("▶ Restart").size(11).color(p.ok))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::ResumeWeave(w.weave_id.clone())),
                    );
                }
                let hide_lbl = if w.is_hidden { "👁 Unhide" } else { "👁 Hide" };
                header_actions = header_actions.push(
                    button(text(hide_lbl).size(11))
                        .padding([4, 9])
                        .style(subtle_button(dark, w.is_hidden, 6.0))
                        .on_press(Message::SetWeaveHidden(w.weave_id.clone(), !w.is_hidden)),
                );
                if self.confirm_delete_weave.as_deref() == Some(w.weave_id.as_str()) {
                    header_actions = header_actions.push(
                        button(text("Confirm Delete").size(11).color(p.danger))
                            .padding([4, 9])
                            .style(subtle_button(dark, true, 6.0))
                            .on_press(Message::ConfirmDeleteWeave(w.weave_id.clone())),
                    );
                    header_actions = header_actions.push(
                        button(text("Cancel").size(11))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::CancelDeleteWeave),
                    );
                } else {
                    header_actions = header_actions.push(
                        button(text("🗑 Delete").size(11).color(p.danger))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::RequestDeleteWeave(w.weave_id.clone())),
                    );
                }
            }
        }

        let weave_header = row![title_el, horizontal_space(), header_actions]
            .align_y(Alignment::Center);

        let scope_opt = (wid != "workspace")
            .then(|| self.weave_scope.as_ref().filter(|s| s.weave_id == wid))
            .flatten();

        let docs_expanded = self.expanded_doc_weaves.contains(wid);
        let weave_ctx = self.ui_render_ctx(docs_expanded, DocScope::WeaveFeed);
        let mut grid_table_ctx = self.ui_render_ctx(docs_expanded, DocScope::WeaveFeed);
        grid_table_ctx.hide_root_collection_bar = true;

        let display_items: &[subverse_core::WeaveItem] = scope_opt
            .map(|s| s.items.as_slice())
            .unwrap_or(self.weave_items.as_slice());
        let is_zoomed = scope_opt.and_then(|s| s.focus_id.as_ref()).is_some();

        let scope_bar: Option<Element<'_, Message>> = scope_opt.and_then(|scope| {
            if !should_show_scope_nav_bar(scope) {
                return None;
            }
            let root_title = summary_opt
                .map(|w| w.title.as_str())
                .unwrap_or(wid)
                .to_string();
            let mut nav = row![].spacing(6).align_y(Alignment::Center);
            if scope.focus_id.is_some() {
                nav = nav.push(
                    button(text("← Up").size(11))
                        .padding([3, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::PopWeaveFocus(wid.to_string())),
                );
            }
            nav = nav.push(
                button(text(root_title).size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, scope.focus_id.is_none(), 6.0))
                    .on_press(Message::SetWeaveFocus(wid.to_string(), None)),
            );
            for (idx, crumb) in scope.breadcrumbs.iter().enumerate() {
                let is_last = idx + 1 == scope.breadcrumbs.len();
                nav = nav.push(text("›").size(12).color(p.text_muted));
                nav = nav.push(
                    button(text(crumb.title.as_str()).size(11))
                        .padding([3, 8])
                        .style(subtle_button(dark, is_last, 6.0))
                        .on_press(Message::SetWeaveFocus(
                            wid.to_string(),
                            Some(crumb.item_id.clone()),
                        )),
                );
            }
            if scope.branch_on_input {
                nav = nav.push(
                    container(text("⑂ Input starts new branch").size(10).color(p.accent))
                        .padding([2, 7])
                        .style(chip_box(dark, 5.0)),
                );
            }

            Some(
                container(nav.wrap())
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(chip_box(dark, 7.0))
                    .into(),
            )
        });

        let floating_mode_overlay: Option<Element<'_, Message>> = scope_opt.and_then(|scope| {
            if scope.items.len() < 2 {
                return None;
            }
            let mut mode_bar = row![].spacing(2).align_y(Alignment::Center);
            for (tip, mode) in [
                ("List view", subverse_core::CollectionMode::List),
                ("Grid view", subverse_core::CollectionMode::Grid),
            ] {
                let is_active = scope.active_mode == mode;
                mode_bar = mode_bar.push(with_tooltip(
                    button(view_mode_icon(mode, is_active, dark))
                        .padding([4, 6])
                        .style(subtle_button(dark, is_active, 6.0))
                        .on_press(Message::SetWeaveScopeMode(wid.to_string(), mode)),
                    tip,
                    dark,
                ));
            }
            if scope.supports_table {
                let is_active = scope.active_mode == subverse_core::CollectionMode::Table;
                mode_bar = mode_bar.push(with_tooltip(
                    button(view_mode_icon(
                        subverse_core::CollectionMode::Table,
                        is_active,
                        dark,
                    ))
                    .padding([4, 6])
                    .style(subtle_button(dark, is_active, 6.0))
                    .on_press(Message::SetWeaveScopeMode(
                        wid.to_string(),
                        subverse_core::CollectionMode::Table,
                    )),
                    "Table view",
                    dark,
                ));
            }

            let pill = opaque(
                container(mode_bar)
                    .padding([3, 4])
                    .style(floating_pill_box(dark, 8.0)),
            );

            Some(
                container(pill)
                    .padding(Padding {
                        top: 6.0,
                        right: 20.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::End)
                    .align_y(Alignment::Start)
                    .into(),
            )
        });

        let items_body: Element<'_, Message> = if display_items.is_empty() && !is_zoomed {
            let starter_actions: Vec<&SuggestedWord> = if wid != "workspace" {
                self.suggested_words
                    .iter()
                    .filter(|sw| {
                        sw.spec_summary.starts_with("( 🔳 --")
                            && (sw.is_peer_word || sw.score >= 50)
                            && sw.word != "🔳"
                    })
                    .take(4)
                    .collect()
            } else {
                Vec::new()
            };
            let hint_el = text(if has_local_input {
                "No items yet. Send input below or drag a value from the Stack Strip."
            } else {
                "No derived items emitted by this weave yet."
            })
            .size(12)
            .color(p.text_muted);

            if starter_actions.is_empty() {
                container(hint_el)
                    .padding(12)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                let mut cards_col = column![
                    text("Quick actions in this weave:")
                        .size(12)
                        .color(p.text_primary),
                ]
                .spacing(8)
                .width(Length::Fill);
                let mut cards_row = row![].spacing(8);
                for sw in starter_actions {
                    let subtitle = sw
                        .doc
                        .as_deref()
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .unwrap_or("Run action onto stack");
                    let card_content = column![
                        row![
                            text(sw.word.as_str()).size(13).font(Font::MONOSPACE),
                            text(format!("[{}]", sw.module))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(if sw.is_peer_word {
                                    p.peer_accent
                                } else {
                                    p.text_muted
                                }),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        text(subtitle).size(11).color(p.text_muted),
                    ]
                    .spacing(3);
                    let card_btn = if sw.is_peer_word {
                        button(card_content)
                            .padding([8, 12])
                            .style(peer_word_button(dark, true, 9.0))
                            .on_press(Message::RunWord(sw.word.clone()))
                    } else {
                        button(card_content)
                            .padding([8, 12])
                            .style(subtle_button(dark, true, 9.0))
                            .on_press(Message::RunWord(sw.word.clone()))
                    };
                    cards_row = cards_row.push(card_btn);
                }
                cards_col = cards_col.push(cards_row.wrap()).push(hint_el);
                container(cards_col)
                    .padding(12)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            }
        } else {
            let mut items_col = column![].spacing(10).width(Length::Fill);
            if let Some(scope) = scope_opt {
                if scope.focus_id.is_some() && !scope.branch_on_input {
                    if let Some(ref header) = scope.focused_header {
                        items_col = items_col.push(
                            container(
                                column![
                                    text("Focused scope")
                                        .size(10)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                    render_ui_tree(&header.content, &weave_ctx)
                                        .map(Message::UiTreeAction),
                                ]
                                .spacing(6)
                                .width(Length::Fill),
                            )
                            .padding(8)
                            .width(Length::Fill)
                            .style(card_box(dark, false, 8.0)),
                        );
                    }
                }
                if let Some(col_tree) = scope
                    .collection_tree
                    .as_ref()
                    .filter(|_| scope.active_mode != subverse_core::CollectionMode::List)
                {
                    items_col = items_col.push(
                        render_ui_tree(col_tree, &grid_table_ctx).map(Message::UiTreeAction),
                    );
                } else if display_items.is_empty() {
                    items_col = items_col.push(
                        text("No items in this scope yet. Send input below to reply here.")
                            .size(12)
                            .color(p.text_muted),
                    );
                } else {
                    for item in display_items {
                        items_col = items_col.push(
                            render_ui_tree(&item.content, &weave_ctx).map(Message::UiTreeAction),
                        );
                    }
                }
            } else {
                for item in display_items {
                    items_col = items_col.push(
                        render_ui_tree(&item.content, &weave_ctx).map(Message::UiTreeAction),
                    );
                }
            }
            scrollable(
                container(items_col)
                    .padding(Padding {
                        top: 4.0,
                        right: 16.0,
                        bottom: 8.0,
                        left: 4.0,
                    })
                    .width(Length::Fill),
            )
            .id(DocScope::WeaveFeed.scrollable_id())
            .on_scroll(Message::WeaveFeedScrolled)
            .height(Length::Fill)
            .into()
        };

        let active_drag_pill = self
            .stack_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| self.stack.get(d.slot as usize));
        let is_drop_hovered = active_drag_pill.is_some()
            && self.weave_drop_target.as_deref() == Some(wid);

        // Keep `weave_top` at child index 0 and `items_area` at child index 1 of `weave_inner`,
        // and keep `items_body` (the feed `Scrollable`) at child index 0 of a single flat `Stack`.
        // Conditionally nesting `stack!` or inserting siblings before `items_area` shifts widget
        // positions in `iced`'s positional `Tree::diff`, destroying `scrollable::State` and
        // resetting the feed scroll offset to 0.0 (the top).
        let mut weave_top = column![weave_header, horizontal_rule(1)]
            .spacing(8)
            .width(Length::Fill);

        if let Some(sb) = scope_bar {
            weave_top = weave_top.push(sb);
        }

        if let Some(drag_pill) = active_drag_pill {
            if allow_local_write {
                let banner_text = if !drag_pill.can_send_to_weave {
                    format!(
                        "Stack #{} ({}) cannot be sent directly to a weave",
                        drag_pill.index,
                        if is_empty_list_pill(drag_pill) {
                            "🔳"
                        } else {
                            drag_pill.type_name.as_str()
                        }
                    )
                } else if is_drop_hovered {
                    format!(
                        "Release to send Stack #{} ({}) to this weave",
                        drag_pill.index,
                        format_pill_colon_label(drag_pill)
                    )
                } else {
                    format!(
                        "Drop Stack #{} ({}) here to send to this weave",
                        drag_pill.index,
                        format_pill_colon_label(drag_pill)
                    )
                };
                weave_top = weave_top.push(
                    container(
                        text(banner_text)
                            .size(12)
                            .color(if !drag_pill.can_send_to_weave {
                                p.warn
                            } else if is_drop_hovered {
                                p.ok
                            } else {
                                p.accent
                            }),
                    )
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
                );
            }
        }

        let jump_overlay: Option<Element<'_, Message>> = (!display_items.is_empty()
            && (self.weave_feed_unread_below > 0 || !self.weave_feed_at_bottom))
            .then(|| {
                let has_unread = self.weave_feed_unread_below > 0;
                let pill_label = if has_unread {
                    if self.weave_feed_unread_below == 1 {
                        "↓ 1 new message".to_string()
                    } else {
                        format!("↓ {} new messages", self.weave_feed_unread_below)
                    }
                } else {
                    "↓ Latest".to_string()
                };
                let jump_btn = if has_unread {
                    button(text(pill_label).size(12))
                        .padding([6, 12])
                        .style(primary_button(dark, 16.0))
                        .on_press(Message::JumpWeaveFeedToBottom)
                } else {
                    button(text(pill_label).size(12))
                        .padding([6, 12])
                        .style(subtle_button(dark, true, 16.0))
                        .on_press(Message::JumpWeaveFeedToBottom)
                };
                container(jump_btn)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Right)
                    .align_y(iced::alignment::Vertical::Bottom)
                    .padding(Padding {
                        top: 0.0,
                        right: 20.0,
                        bottom: 12.0,
                        left: 0.0,
                    })
                    .into()
            });

        let items_area: Element<'_, Message> = stack![items_body]
            .push_maybe(floating_mode_overlay)
            .push_maybe(jump_overlay)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

        let mut weave_inner = column![weave_top, items_area]
            .spacing(8)
            .height(Length::Fill);

        if allow_local_write {
            let input_placeholder = if scope_opt.is_some_and(|s| s.branch_on_input) {
                let scope_name = scope_opt
                    .and_then(|s| s.breadcrumbs.last().map(|b| b.title.as_str()))
                    .or_else(|| summary_opt.map(|w| w.title.as_str()))
                    .unwrap_or(wid);
                format!("Start new conversation in {scope_name} (Enter to send)…")
            } else if is_zoomed {
                "Reply in this conversation (Enter to send)…".to_string()
            } else {
                "Send input to weave (Enter to send)…".to_string()
            };
            let input_dock = row![
                with_tooltip(
                    button(text("📝").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::OpenDocComposer),
                    "Compose Markdown document -> Stack (ToS)",
                    dark,
                ),
                with_tooltip(
                    button(
                        text(if self.voice_recorder.is_some() {
                            "⏹"
                        } else {
                            "🎙️"
                        })
                        .size(15)
                        .font(EMOJI_FONT),
                    )
                    .padding([4, 8])
                    .style(subtle_button(dark, self.voice_recorder.is_some(), 6.0))
                    .on_press(if self.voice_recorder.is_some() {
                        Message::StopVoiceRecording
                    } else {
                        Message::StartVoiceRecording
                    }),
                    if self.voice_recorder.is_some() {
                        "Stop voice recording -> Stack (ToS)"
                    } else {
                        "Record voice note -> Stack (ToS)"
                    },
                    dark,
                ),
                with_tooltip(
                    button(text("🖼️").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::PickImageFile {
                            send_to_weave: Some(wid.to_string()),
                        }),
                    "Attach & send image file (or drop an image onto window)",
                    dark,
                ),
                with_tooltip(
                    button(text("📎").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::PickAnyFile {
                            send_to_weave: Some(wid.to_string()),
                        }),
                    "Attach & send any file (or drop onto window)",
                    dark,
                ),
                with_tooltip(
                    button(text("📍").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, !self.active_location_shares.is_empty(), 6.0))
                        .on_press(Message::OpenLocationShareModal {
                            send_to_weave: Some(wid.to_string()),
                        }),
                    "Share current or timed live location stream",
                    dark,
                ),
                text_input(&input_placeholder, &self.input_draft)
                    .size(13)
                    .on_input(Message::InputDraftChanged)
                    .on_submit(Message::SendToWeave)
                    .width(Length::Fill),
                button(text("Send").size(13))
                    .padding([6, 14])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::SendToWeave),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            weave_inner = weave_inner.push(input_dock);
        } else if has_local_input {
            let owner_opt = self
                .active_weave_persona_status
                .as_ref()
                .and_then(|st| st.owner.clone());
            let owner_lbl = owner_opt
                .as_ref()
                .map(|o| o.display_name.as_str())
                .unwrap_or("its owner");
            let lock_msg = format!(
                "🔒 Read-only while acting as {} — owned by {}",
                self.active_persona.display_name, owner_lbl
            );
            let mut lock_row = row![
                selectable_text(lock_msg).size(12).color(p.warn),
                horizontal_space(),
            ]
                .spacing(8)
                .align_y(Alignment::Center);
            if let Some(owner) = owner_opt {
                lock_row = lock_row.push(
                    button(text(format!("Act as {}", owner.display_name)).size(12))
                        .padding([5, 11])
                        .style(primary_button(dark, 6.0))
                        .on_press(Message::SwitchActivePersona(owner.root_address)),
                );
            }
            weave_inner = weave_inner.push(
                container(lock_row)
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(chip_box(dark, 7.0)),
            );
        }

        let weave_box = if active_drag_pill.is_some() && allow_local_write {
            container(weave_inner)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(drop_target_box(dark, is_drop_hovered))
        } else {
            container(weave_inner)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
        };

        let mut weave_area = mouse_area(weave_box);
        if allow_local_write {
            weave_area = weave_area
                .on_enter(Message::WeaveDropTargetEnter(wid.to_string()))
                .on_exit(Message::WeaveDropTargetExit(wid.to_string()));
        }
        weave_area.into()
    }

    pub(crate) fn view_workbench(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        // 1. Live Stack Strip (ToS on left)
        let mut stack_header = row![
            text(format!("Stack ({})", self.stack.len()))
                .size(12)
                .font(Font::MONOSPACE)
                .color(p.text_muted),
            with_tooltip(
                button(text("📝 New Doc").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::OpenDocComposer),
                "Compose Markdown document -> Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(
                    text(if self.voice_recorder.is_some() {
                        "⏹ Stop Rec"
                    } else {
                        "🎙️ Record"
                    })
                    .size(11),
                )
                .padding([3, 8])
                .style(subtle_button(dark, self.voice_recorder.is_some(), 6.0))
                .on_press(if self.voice_recorder.is_some() {
                    Message::StopVoiceRecording
                } else {
                    Message::StartVoiceRecording
                }),
                "Record voice note straight onto Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(text("🖼️ Image").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PickImageFile {
                        send_to_weave: None
                    }),
                "Import image file onto Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(text("📎 File").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PickAnyFile {
                        send_to_weave: None
                    }),
                "Attach any file onto Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(
                    text(if self.active_location_shares.is_empty() {
                        "📍 Location".to_string()
                    } else {
                        format!("🟢 Location ({})", self.active_location_shares.len())
                    })
                    .size(11),
                )
                .padding([3, 8])
                .style(subtle_button(dark, !self.active_location_shares.is_empty(), 6.0))
                .on_press(Message::OpenLocationShareModal {
                    send_to_weave: None
                }),
                "Share current or timed live location onto Stack (ToS)",
                dark,
            ),
            horizontal_space(),
        ]
        .align_y(Alignment::Center)
        .spacing(6);

        if !self.stack.is_empty() {
            if self.active_weave_id.is_some() && self.inspected_tree.is_some() {
                stack_header = stack_header.push(with_tooltip(
                    button(
                        text(if self.show_workbench_inspector {
                            "Hide Inspector"
                        } else {
                            "Show Inspector"
                        })
                        .size(11),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, self.show_workbench_inspector, 6.0))
                    .on_press(Message::ToggleWorkbenchInspector),
                    "Toggle Stack Inspector split inside the Workbench pane",
                    dark,
                ));
            }
            stack_header = stack_header.push(
                button(
                    text(if self.stack_edit_mode {
                        "✓ Done Editing"
                    } else {
                        "✎ Edit Stack"
                    })
                    .size(11),
                )
                .padding([3, 8])
                .style(subtle_button(dark, self.stack_edit_mode, 6.0))
                .on_press(Message::ToggleStackEdit),
            );
        }

        let stack_strip_el: Element<'_, Message> = if self.stack.is_empty() {
            text("Stack empty — evaluate kcats below or click a schema on the left.")
                .size(12)
                .color(p.text_muted)
                .into()
        } else {
            let active_drag_pill = self
                .stack_drag
                .as_ref()
                .filter(|d| d.active)
                .and_then(|d| self.stack.get(d.slot as usize))
                .cloned();
            let mut pills_row = row![].spacing(8).align_y(Alignment::Center);
            for pill in &self.stack {
                let selected = pill.index == self.selected_slot;
                let type_color = hue_to_color(pill.type_hue, dark);
                let slot_tag = if pill.index == 0 {
                    "ToS".to_string()
                } else {
                    format!("#{}", pill.index)
                };

                let is_being_dragged = active_drag_pill
                    .as_ref()
                    .is_some_and(|d| d.index == pill.index);
                let drop_check = active_drag_pill
                    .as_ref()
                    .filter(|d| d.index != pill.index)
                    .map(|d| can_drag_put_into(d, pill));
                let eligible_target = drop_check.as_ref().is_some_and(|r| r.is_ok());
                let is_drop_hovered =
                    drop_check.is_some() && self.stack_slot_drop_target == Some(pill.index);
                let hovered_valid = is_drop_hovered && eligible_target;
                let hovered_invalid_pipe = is_drop_hovered
                    && pill.is_append_only
                    && drop_check.as_ref().is_some_and(|r| r.is_err());

                let empty_list = is_empty_list_pill(pill);
                let mut top_row = row![text(slot_tag)
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted)]
                .spacing(5)
                .align_y(Alignment::Center);
                if !empty_list {
                    top_row = top_row.push(
                        text(pill.type_name.as_str())
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(type_color),
                    );
                }
                if hovered_valid {
                    top_row = top_row.push(
                        row![
                            text("📮").size(11).font(EMOJI_FONT),
                            text("drop").size(10).color(p.ok),
                        ]
                        .spacing(2)
                        .align_y(Alignment::Center),
                    );
                }

                let summary_el: Element<'_, Message> = if empty_list {
                    text("🔳").size(14).font(EMOJI_FONT).into()
                } else {
                    text(pill.summary.as_str())
                        .size(12)
                        .color(p.text_primary)
                        .into()
                };

                let mut pill_inner = column![top_row, summary_el].spacing(2);

                if self.stack_edit_mode {
                    let mut edit_ops = row![].spacing(4).align_y(Alignment::Center);
                    if pill.index > 0 {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("←").size(12))
                                .padding([2, 6])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::MoveStackSlot {
                                    from: pill.index,
                                    to: pill.index - 1,
                                }),
                            "Move slot toward ToS",
                            dark,
                        ));
                    }
                    if (pill.index as usize) + 1 < self.stack.len() {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("→").size(12))
                                .padding([2, 6])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::MoveStackSlot {
                                    from: pill.index,
                                    to: pill.index + 1,
                                }),
                            "Move slot deeper in stack",
                            dark,
                        ));
                    }
                    if pill.is_container && pill.index > 0 {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(
                                row![
                                    text("📮").size(14).font(EMOJI_FONT),
                                    text("Put #0").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([3, 7])
                            .style(subtle_button(dark, true, 4.0))
                            .on_press(Message::PutTosInto(pill.index)),
                            "Put ToS (#0) into this container",
                            dark,
                        ));
                    }
                    let active_accepts_input = self
                        .active_weave_summary()
                        .map(|w| w.has_local_input)
                        .unwrap_or(false)
                        && self
                            .active_weave_persona_status
                            .as_ref()
                            .map(|s| s.writable_by_active)
                            .unwrap_or(true);
                    if active_accepts_input && pill.can_send_to_weave {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("↑ Weave").size(11))
                                .padding([3, 7])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::SendSlotToWeave(pill.index)),
                            "Send this stack slot to the active weave",
                            dark,
                        ));
                    }
                    edit_ops = edit_ops.push(with_tooltip(
                        button(text("🗑️").size(14).font(EMOJI_FONT))
                            .padding([3, 7])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::DropStackSlot(pill.index)),
                        "Drop this stack slot",
                        dark,
                    ));
                    pill_inner = pill_inner.push(edit_ops);
                } else if pill.type_name.eq_ignore_ascii_case("error") {
                    pill_inner = pill_inner.push(with_tooltip(
                        button(text("✕").size(11).color(p.danger))
                            .padding([2, 6])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::DropStackSlot(pill.index)),
                        "Dismiss error item",
                        dark,
                    ));
                }

                let pill_box = container(pill_inner)
                    .padding([6, 10])
                    .style(move |_theme| {
                        let bg = if selected {
                            p.accent_soft
                        } else {
                            p.bg_elevated
                        };
                        let box_bg = if hovered_valid {
                            Color {
                                a: if dark { 0.18 } else { 0.12 },
                                ..p.ok
                            }
                        } else if hovered_invalid_pipe {
                            Color {
                                a: if dark { 0.16 } else { 0.10 },
                                ..p.warn
                            }
                        } else if is_being_dragged {
                            Color { a: 0.45, ..bg }
                        } else {
                            bg
                        };
                        let border_color = if hovered_valid {
                            p.ok
                        } else if hovered_invalid_pipe {
                            p.warn
                        } else if selected || is_being_dragged || eligible_target {
                            p.accent
                        } else {
                            p.border_subtle
                        };
                        let border_width = if hovered_valid || hovered_invalid_pipe {
                            2.0
                        } else if selected || eligible_target {
                            1.5
                        } else {
                            1.0
                        };
                        container::Style {
                            background: Some(Background::Color(box_bg)),
                            border: iced::Border {
                                color: border_color,
                                width: border_width,
                                radius: 8.0.into(),
                            },
                            text_color: Some(p.text_primary),
                            ..Default::default()
                        }
                    });

                pills_row = pills_row.push(
                    mouse_area(pill_box)
                        .on_press(Message::StackPillPressed(pill.index))
                        .on_enter(Message::StackSlotDropTargetEnter(pill.index))
                        .on_exit(Message::StackSlotDropTargetExit(pill.index))
                        .interaction(if is_being_dragged {
                            mouse::Interaction::Grabbing
                        } else {
                            mouse::Interaction::Grab
                        }),
                );
            }

            scrollable(pills_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .into()
        };

        // 2. Spec-driven Suggested Words strip + Expandable Module Browser + Pinned Inspector + REPL controls
        let header_content: Element<'_, Message> = if let Some(ref rec) = self.voice_recorder {
            column![stack_header, self.view_recording_banner(rec)]
                .spacing(6)
                .width(Length::Fill)
                .into()
        } else {
            stack_header.into()
        };
        let header_slot: Element<'_, Message> = container(header_content)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();
        let strip_slot: Element<'_, Message> = container(stack_strip_el)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();

        let clear_btn = button(text("Clear").size(12))
            .padding([4, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(Message::ClearEditor);
        let eval_btn = if self.eval_in_flight {
            button(text("⏳ Running…").size(12))
                .padding([4, 12])
                .style(subtle_button(dark, false, 6.0))
        } else {
            button(text("▶ Eval (Ctrl+Enter)").size(12))
                .padding([4, 12])
                .style(primary_button(dark, 6.0))
                .on_press(Message::RunEditor)
        };

        let mut spec_col = column![].spacing(6).width(Length::Fill);

        if !self.words_expanded {
            let mut words_row = row![text("[spec]:")
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted)]
            .spacing(6)
            .align_y(Alignment::Center);

            for sw in self.suggested_words.iter().take(14) {
                let is_insp = self.inspected_word.as_deref() == Some(sw.word.as_str());
                words_row = words_row.push(render_word_chip(sw, is_insp, dark));
            }
            let words_scroll = scrollable(words_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill);

            let total_words = self.suggested_words.len();
            let toggle_label = if total_words > 14 {
                format!("… (+{})", total_words - 14)
            } else {
                format!("Browse ({total_words})")
            };
            let expand_btn = button(text(toggle_label).size(11).font(Font::MONOSPACE))
                .padding([4, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::ToggleWordsExpanded);

            spec_col = spec_col.push(
                row![words_scroll, expand_btn, clear_btn, eval_btn]
                    .spacing(6)
                    .align_y(Alignment::Center),
            );
        } else {
            let total_words = self.suggested_words.len();
            let mut mod_row = row![
                text("[spec]:")
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
                button(text(format!("All ({total_words})")).size(11).font(Font::MONOSPACE))
                    .padding([3, 8])
                    .style(subtle_button(dark, self.selected_word_module.is_none(), 6.0))
                    .on_press(Message::SelectWordModule(None)),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            for mc in &self.word_modules {
                let active = self.selected_word_module.as_deref() == Some(mc.module.as_str());
                mod_row = mod_row.push(
                    button(
                        text(format!("{} ({})", mc.module, mc.count))
                            .size(11)
                            .font(Font::MONOSPACE),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, active, 6.0))
                    .on_press(Message::SelectWordModule(Some(mc.module.clone()))),
                );
            }

            let mod_scroll = scrollable(mod_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill);

            let collapse_btn = button(text("Collapse").size(11).font(Font::MONOSPACE))
                .padding([4, 9])
                .style(subtle_button(dark, true, 6.0))
                .on_press(Message::ToggleWordsExpanded);

            spec_col = spec_col.push(
                row![mod_scroll, collapse_btn, clear_btn, eval_btn]
                    .spacing(6)
                    .align_y(Alignment::Center),
            );

            let filtered_chips: Vec<Element<'_, Message>> = self
                .suggested_words
                .iter()
                .filter(|sw| {
                    self.selected_word_module
                        .as_ref()
                        .is_none_or(|m| &sw.module == m)
                })
                .map(|sw| {
                    let is_insp = self.inspected_word.as_deref() == Some(sw.word.as_str());
                    render_word_chip(sw, is_insp, dark)
                })
                .collect();

            let grid_box = container(
                scrollable(
                    container(
                        Row::with_children(filtered_chips)
                            .spacing(6)
                            .align_y(Alignment::Center)
                            .wrap(),
                    )
                    .padding([8, 8])
                    .width(Length::Fill),
                )
                .direction(scrollable::Direction::Vertical(slim_scrollbar()))
                .width(Length::Fill)
                .height(Length::Fixed(164.0)),
            )
            .padding([6, 8])
            .width(Length::Fill)
            .style(card_box(dark, false, 8.0));

            spec_col = spec_col.push(grid_box);
        }

        if let Some(ref w_name) = self.inspected_word {
            let sw_opt = self
                .suggested_words
                .iter()
                .find(|sw| &sw.word == w_name);
            let comp_opt = self
                .completions
                .iter()
                .find(|c| &c.word == w_name);

            if let Some((word_txt, module_txt, spec_s, checks, doc_opt, examples_slice)) = sw_opt
                .map(|sw| {
                    (
                        sw.word.as_str(),
                        sw.module.as_str(),
                        sw.spec_summary.as_str(),
                        sw.slot_checks.as_slice(),
                        sw.doc.as_ref(),
                        sw.examples.as_slice(),
                    )
                })
                .or_else(|| {
                    comp_opt.map(|c| {
                        (
                            c.word.as_str(),
                            c.module.as_str(),
                            c.spec_summary.as_str(),
                            c.slot_checks.as_slice(),
                            c.doc.as_ref(),
                            c.examples.as_slice(),
                        )
                    })
                })
            {
                let is_pure_emoji =
                    !word_txt.is_ascii() && !word_txt.chars().any(|c| c.is_ascii_alphanumeric());
                let detail_header = row![
                    selectable_text(word_txt)
                        .size(if is_pure_emoji { 18 } else { 14 })
                        .font(if is_pure_emoji {
                            EMOJI_FONT
                        } else {
                            Font::MONOSPACE
                        })
                        .color(p.text_primary),
                    selectable_text(format!("[{module_txt}]"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    horizontal_space(),
                    button(text("Insert").size(11).font(Font::MONOSPACE))
                        .padding([2, 8])
                        .style(subtle_button(dark, true, 5.0))
                        .on_press(Message::InsertWord(word_txt.to_string())),
                    button(text("✕").size(11))
                        .padding([2, 6])
                        .style(subtle_button(dark, false, 4.0))
                        .on_press(Message::CloseInspectedWord),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let detail_col = append_word_details_to_col(
                    column![detail_header].spacing(4),
                    spec_s,
                    checks,
                    doc_opt,
                    examples_slice,
                    dark,
                    true,
                );
                spec_col = spec_col.push(
                    container(detail_col)
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(card_box(dark, true, 8.0)),
                );
            }
        }

        let spec_slot: Element<'_, Message> = container(spec_col)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();

        // 3. Fixed positional error banner slot
        let error_slot: Element<'_, Message> = if let Some(ref err) = self.last_error {
            container(
                container(
                    row![
                        selectable_text(format!("Error: {err}"))
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(p.danger)
                            .width(Length::Fill),
                        button(text("Copy").size(11))
                            .padding([2, 8])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::CopyText("error".to_string(), err.clone())),
                        button(text("✕").size(11))
                            .padding([2, 6])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::DismissError),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(card_box(dark, false, 6.0)),
            )
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };

        // 4. Fixed positional Inline Completion Strip (compact chips without specs; specs on hover/right-click)
        let completion_slot: Element<'_, Message> = if !self.completions.is_empty() {
            let hint_label = if self.completion_index.is_some() {
                "Tab ↹ · Space ✓"
            } else {
                "Tab ↹"
            };
            let mut comp_row = row![text(hint_label)
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted)]
            .spacing(6)
            .align_y(Alignment::Center);

            for (idx, c) in self.completions.iter().take(MAX_VISIBLE_COMPLETIONS).enumerate() {
                let is_sel = self.completion_index == Some(idx);
                let is_pure_emoji = !c.word.chars().any(|ch| ch.is_ascii_alphanumeric());
                let mut chip_row = row![text(c.word.as_str())
                    .size(if is_pure_emoji { 16 } else { 13 })
                    .font(if is_pure_emoji {
                        EMOJI_FONT
                    } else {
                        Font::MONOSPACE
                    })
                    .color(p.text_primary)]
                .spacing(5)
                .align_y(Alignment::Center);

                if let Some(ref alias) = c.matched_alias {
                    chip_row = chip_row.push(
                        text(format!("· {alias}"))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                    );
                }
                chip_row = chip_row.push(
                    text(if c.fits_stack { "✓" } else { "⚠" })
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(if c.fits_stack { p.ok } else { p.warn }),
                );

                let comp_btn = button(chip_row)
                    .padding([4, 8])
                    .style(subtle_button(dark, is_sel, 6.0))
                    .on_press(Message::AcceptCompletion(c.word.clone()));
                comp_row = comp_row.push(with_rich_tooltip(
                    mouse_area(comp_btn).on_right_press(Message::InspectWord(c.word.clone())),
                    build_completion_rich_tooltip(c, dark),
                    dark,
                ));
            }

            let mut comp_col = column![scrollable(comp_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill)]
            .spacing(4);

            if let Some(sel) = self
                .completion_index
                .and_then(|idx| self.completions.get(idx))
                .or_else(|| self.completions.first())
            {
                if !sel.fits_stack && !sel.bridges.is_empty() {
                    let mut bridge_row = row![text("Bridge:")
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.warn)]
                    .spacing(6)
                    .align_y(Alignment::Center);

                    for b in &sel.bridges {
                        let btn = button(
                            text(b.code.as_str())
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(p.accent),
                        )
                        .padding([3, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::AcceptCompletion(b.code.clone()));
                        bridge_row =
                            bridge_row.push(with_tooltip(btn, b.explanation.as_str(), dark));
                    }
                    comp_col = comp_col.push(
                        scrollable(bridge_row)
                            .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                            .width(Length::Fill),
                    );
                }
            }

            container(
                container(comp_col)
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(card_box(dark, false, 8.0)),
            )
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };

        // 5. Fixed positional code editor at index 5 (keeps TextEditor focus alive across all updates!)
        let has_completions = !self.completions.is_empty();
        let has_selected_completion = has_completions && self.completion_index.is_some();
        let can_cycle_history = !has_completions
            && (self.history_cursor.is_some() || self.editor.text().trim().is_empty());

        let code_editor = text_editor(&self.editor)
            .placeholder(
                "Write kcats expressions… (Ctrl+Enter eval · Tab complete · Right-click here for word browser)",
            )
            .font(Font::MONOSPACE)
            .size(18)
            .height(Length::Fill)
            .on_action(Message::EditorAction)
            .highlight_with::<KcatsEmojiHighlighter>((), |is_emoji, _theme| {
                if *is_emoji {
                    highlighter::Format {
                        color: None,
                        font: Some(EMOJI_FONT),
                    }
                } else {
                    highlighter::Format::default()
                }
            })
            .key_binding(move |key_press| {
                if key_press.status != text_editor::Status::Focused {
                    return text_editor::Binding::from_key_press(key_press);
                }
                if key_press.key == keyboard::Key::Named(keyboard::key::Named::Enter)
                    && key_press.modifiers.command()
                {
                    return Some(text_editor::Binding::Custom(Message::RunEditor));
                }
                if has_completions {
                    if has_selected_completion
                        && !key_press.modifiers.command()
                        && !key_press.modifiers.alt()
                        && (matches!(
                            key_press.key.as_ref(),
                            keyboard::Key::Named(keyboard::key::Named::Space)
                        ) || key_press.text.as_deref() == Some(" "))
                    {
                        return Some(text_editor::Binding::Custom(
                            Message::AcceptSelectedCompletion,
                        ));
                    }
                    match key_press.key.as_ref() {
                        keyboard::Key::Named(keyboard::key::Named::Tab) => {
                            return Some(text_editor::Binding::Custom(Message::CompletionTab {
                                reverse: key_press.modifiers.shift(),
                            }));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
                            return Some(text_editor::Binding::Custom(Message::CompletionNext));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
                            return Some(text_editor::Binding::Custom(Message::CompletionPrev));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowRight)
                            if has_selected_completion =>
                        {
                            return Some(text_editor::Binding::Custom(Message::CompletionNext));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowLeft)
                            if has_selected_completion =>
                        {
                            return Some(text_editor::Binding::Custom(Message::CompletionPrev));
                        }
                        keyboard::Key::Named(keyboard::key::Named::Escape) => {
                            return Some(text_editor::Binding::Custom(
                                Message::DismissCompletions,
                            ));
                        }
                        _ => {}
                    }
                } else if can_cycle_history {
                    match key_press.key.as_ref() {
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
                            return Some(text_editor::Binding::Custom(Message::HistoryPrev));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
                            return Some(text_editor::Binding::Custom(Message::HistoryNext));
                        }
                        _ => {}
                    }
                }
                if !key_press.modifiers.command() {
                    if key_press.text.as_deref() == Some("[") {
                        return Some(text_editor::Binding::Custom(Message::EditorOpenBracket));
                    }
                    if key_press.text.as_deref() == Some("]") {
                        return Some(text_editor::Binding::Custom(Message::EditorCloseBracket));
                    }
                    if !key_press.modifiers.alt()
                        && matches!(
                            key_press.key.as_ref(),
                            keyboard::Key::Named(keyboard::key::Named::Backspace)
                        )
                    {
                        return Some(text_editor::Binding::Custom(Message::EditorBackspace));
                    }
                }
                text_editor::Binding::from_key_press(key_press)
            });

        let editor_slot: Element<'_, Message> = container(
            mouse_area(code_editor).on_right_press(Message::ToggleWordsExpanded),
        )
        .id(workbench_editor_container_id())
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

        let col = column![
            header_slot,
            strip_slot,
            spec_slot,
            error_slot,
            completion_slot,
            editor_slot,
        ]
        .spacing(0);

        let show_inspector = self.active_weave_id.is_some()
            && self.inspected_tree.is_some()
            && self.show_workbench_inspector;

        let workbench_main = container(col.height(Length::Fill))
            .padding(10)
            .width(if show_inspector {
                Length::FillPortion(3)
            } else {
                Length::Fill
            })
            .height(Length::Fill);

        let inspector_slot: Element<'_, Message> = if show_inspector {
            container(
                row![
                    vertical_rule(1),
                    container(self.view_stack_inspector_canvas())
                        .width(Length::Fill)
                        .height(Length::Fill),
                ]
                .spacing(0)
                .width(Length::Fill)
                .height(Length::Fill),
            )
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .into()
        } else {
            container(Space::with_width(0))
                .width(Length::Shrink)
                .into()
        };

        row![workbench_main, inspector_slot]
            .spacing(0)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

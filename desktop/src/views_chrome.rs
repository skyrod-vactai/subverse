#[allow(unused_imports)]
use crate::*;
use crate::selectable_text::selectable_text;
#[allow(unused_imports)]
use iced::widget::column;

impl SubverseDesktop {
    pub(crate) fn view(&self) -> Element<'_, Message> {
        crate::map_widget::begin_map_view_frame();
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let top_bar = self.view_top_bar();
        let grid = pane_grid(&self.panes, |_pane_id, pane_kind, _is_maximized| {
            let content: Element<'_, Message> = match pane_kind {
                IdePane::Sidebar => self.view_sidebar(),
                IdePane::Inspector => self.view_inspector(),
                IdePane::Workbench => self.view_workbench(),
            };
            pane_grid::Content::new(content).style(panel_box(dark))
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(6)
        .on_resize(8, Message::PaneResized)
        .on_drag(Message::PaneDragged);

        let drawer_slot: Element<'_, Message> = if let Some(drawer) = self.open_drawer {
            container(self.view_drawer(drawer))
                .width(Length::Fill)
                .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };
        let notify_banner: Element<'_, Message> = if let Some(ref notif) = self.active_notification {
            container(
                row![
                    button(
                        row![
                            text("🔔").size(13).font(EMOJI_FONT),
                            text(format!("{}: {}", notif.title, notif.body))
                                .size(12)
                                .color(p.text_primary),
                            horizontal_space(),
                            text("Open Weave →").size(11).color(p.accent),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .width(Length::Fill)
                    .style(subtle_button(dark, true, 6.0))
                    .on_press(Message::OpenNotificationWeave(notif.weave_id.clone())),
                    button(text("Copy").size(11))
                        .padding([5, 9])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::CopyText(
                            "notification".to_string(),
                            format!("{}: {}", notif.title, notif.body),
                        )),
                    button(text("✕").size(12))
                        .padding([5, 9])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::DismissNotification),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .width(Length::Fill)
            .style(panel_box(dark))
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };
        let root_col = column![
            top_bar,
            notify_banner,
            drawer_slot,
            container(grid)
                .padding(6)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(0);

        let base_root: Element<'_, Message> = container(root_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(Background::Color(p.bg_app)),
                text_color: Some(p.text_primary),
                ..Default::default()
            })
            .into();

        // Always keep `base_root` at child index 0 of a single top-level `Stack` and push
        // transient overlays (modals, drag ghosts, peek-ID, copy toast) as sibling layers above it.
        // Switching between bare `base_root` and nested `stack![base_root, ...]` changes the root
        // child layout in `iced`'s positional `Tree::diff`, wiping out `pane_grid`, `Scrollable`
        // offsets, and `TextEditor` focus whenever an overlay opens or closes.
        let mut root_stack = stack![base_root]
            .width(Length::Fill)
            .height(Length::Fill);

        if self.onboarding.status.stage != OnboardingStage::Ready {
            let overlay = view_onboarding_overlay(&self.onboarding, dark).map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if self.onboarding.profile_modal_open {
            let overlay = view_persona_profile_modal(
                &self.onboarding,
                &self.active_persona.root_address,
                dark,
            )
            .map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if self.onboarding.qr_modal_open {
            let overlay = view_qr_intro_modal(&self.onboarding, dark).map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if self.onboarding.pair_modal_open {
            let overlay = view_link_device_modal(&self.onboarding, dark).map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if let Some(ref pending) = self.onboarding.online_accept {
            let overlay = view_online_accept_modal(pending, dark).map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if self.onboarding.broker_intro.open {
            let overlay = view_broker_intro_modal(
                &self.onboarding.broker_intro,
                &self.trusted_contacts,
                dark,
            )
            .map(Message::Onboarding);
            root_stack = root_stack.push(opaque(overlay));
        } else if let Some(ref lb) = self.lightbox {
            let (w, h) = lb.dimensions;
            let modal_header = row![
                text("🖼️").size(16).font(EMOJI_FONT),
                selectable_text(lb.title.as_str())
                    .size(15)
                    .color(p.text_primary),
                horizontal_space(),
                selectable_text(format!("{w}×{h} · Scroll to zoom, drag to pan"))
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
                button(text("✕ Close (Esc)").size(12))
                    .padding([5, 11])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::CloseLightbox),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            let modal_card = container(
                column![
                    modal_header,
                    horizontal_rule(1),
                    container(
                        iced_image::viewer(lb.handle.clone())
                            .width(Length::Fill)
                            .height(Length::Fill),
                    )
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(chip_box(dark, 8.0)),
                ]
                .spacing(10)
                .width(Length::Fill)
                .height(Length::Fill),
            )
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(card_box(dark, true, 12.0));

            root_stack = root_stack.push(modal_backdrop_layer(modal_card, 28));
        } else if let Some(ref rm) = self.relations_modal {
            root_stack = root_stack.push(modal_backdrop_layer(self.view_relations_modal(rm), 36));
        } else if let Some(ref dr) = self.doc_reader {
            root_stack = root_stack.push(modal_backdrop_layer(self.view_doc_reader_modal(dr), 28));
        } else if let Some(ref comp) = self.doc_composer {
            root_stack =
                root_stack.push(modal_backdrop_layer(self.view_doc_composer_modal(comp), 28));
        } else if let Some(ref loc_modal) = self.location_share_modal {
            root_stack = root_stack.push(modal_backdrop_layer(
                self.view_location_share_modal(loc_modal),
                28,
            ));
        } else if let Some((exp_tree, exp_node)) = self
            .expanded_map_id
            .as_deref()
            .and_then(|mid| self.find_map_node_in_ui(mid))
        {
            let map_ctx = self.ui_render_ctx(false, DocScope::WeaveFeed);
            if let Some(modal_el) =
                crate::map_widget::render_expanded_map_modal(exp_tree, exp_node, &map_ctx)
            {
                root_stack = root_stack.push(modal_backdrop_layer(
                    modal_el.map(Message::UiTreeAction),
                    24,
                ));
            }
        } else if let Some(drag) = self.stack_drag.as_ref().filter(|d| d.active) {
            if let (Some(pos), Some(pill)) = (drag.current, self.stack.get(drag.slot as usize)) {
                let type_color = hue_to_color(pill.type_hue, dark);
                let (badge_hint, hint_color) = if let Some(dst_pill) = self
                    .stack_slot_drop_target
                    .filter(|&d| d != drag.slot)
                    .and_then(|d| self.stack.get(d as usize))
                {
                    match can_drag_put_into(pill, dst_pill) {
                        Ok(()) => (
                            format!("📮 Put into {}", pill_summary_label(dst_pill)),
                            p.ok,
                        ),
                        Err(msg) if dst_pill.is_append_only => (msg.to_string(), p.warn),
                        Err(_) => ("Drag to stream, container, or weave".to_string(), p.text_muted),
                    }
                } else if self.weave_drop_target.is_some() {
                    if pill.can_send_to_weave {
                        ("Drop to send →".to_string(), p.ok)
                    } else {
                        ("Cannot send".to_string(), p.warn)
                    }
                } else {
                    ("Drag to stream, container, or weave".to_string(), p.text_muted)
                };
                let empty_list = is_empty_list_pill(pill);
                let mut ghost_top = row![text(format!("#{}", pill.index))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted)]
                .spacing(6)
                .align_y(Alignment::Center);
                if !empty_list {
                    ghost_top = ghost_top.push(
                        text(pill.type_name.as_str())
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(type_color),
                    );
                }
                ghost_top = ghost_top.push(text(badge_hint).size(10).color(hint_color));
                let ghost_summary: Element<'_, Message> = if empty_list {
                    text("🔳").size(14).font(EMOJI_FONT).into()
                } else {
                    text(pill.summary.as_str())
                        .size(12)
                        .color(p.text_primary)
                        .into()
                };
                let ghost = container(column![ghost_top, ghost_summary].spacing(2))
                    .padding([6, 10])
                    .style(card_box(dark, true, 8.0));

                let positioned = container(ghost)
                    .padding(Padding {
                        top: (pos.y + 14.0).max(0.0),
                        left: (pos.x + 14.0).max(0.0),
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .width(Length::Fill)
                    .height(Length::Fill);

                root_stack = root_stack.push(positioned);
            }
        }

        if let Some(ref peek) = self.peek_id {
            root_stack = root_stack.push(modal_backdrop_layer(self.view_peek_id_modal(peek), 24));
        }

        if let Some(ref id_res) = self.identity_resolution_modal {
            root_stack = root_stack.push(modal_backdrop_layer(
                self.view_identity_resolution_modal(id_res),
                24,
            ));
        }

        if let Some(ref ov_modal) = self.identity_overlay_modal {
            root_stack = root_stack.push(modal_backdrop_layer(
                self.view_identity_overlay_modal(ov_modal),
                24,
            ));
        }

        if self.location_permission_prompt.is_some() {
            root_stack =
                root_stack.push(modal_backdrop_layer(self.view_location_permission_modal(), 28));
        }

        if let Some((_, ref msg)) = self.copy_toast {
            let toast_pill = container(
                text(msg.as_str())
                    .size(12)
                    .color(if dark {
                        Color::from_rgb8(232, 238, 246)
                    } else {
                        Color::WHITE
                    }),
            )
            .padding([6, 14])
            .style(move |_theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.08, 0.11, 0.16, 0.92))),
                border: iced::Border {
                    color: p.accent,
                    width: 1.0,
                    radius: 14.0.into(),
                },
                ..Default::default()
            });

            let toast_overlay = container(toast_pill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 20.0,
                    left: 0.0,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End);

            root_stack = root_stack.push(toast_overlay);
        }

        root_stack.into()
    }

    pub(crate) fn ui_render_ctx<'a>(
        &'a self,
        expand_documents_inline: bool,
        doc_scope: DocScope,
    ) -> UiRenderCtx<'a> {
        UiRenderCtx {
            node: &self.node,
            mode_overrides: &self.collection_modes,
            map_states: &self.map_states,
            active_audio: self.audio_player.active_view(),
            audio_speed: self.audio_player.playback_speed(),
            doc_scope,
            expand_documents_inline,
            in_stack_inspector: matches!(doc_scope, DocScope::Inspector),
            hide_root_collection_bar: false,
            response_draft: self.response_draft.as_ref(),
            stack_tos: self.stack.first().filter(|sp| sp.can_send_to_weave),
            suppress_inline_respond_for: None,
            dark: self.dark_mode,
        }
    }

    pub(crate) fn view_recording_banner<'a>(&self, rec: &VoiceRecorder) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let secs = rec.elapsed_ms() / 1000;
        let bars = rec.live_bars();

        let mut meter_row = row![
            text("🔴").size(13).font(EMOJI_FONT),
            text(format!("Recording {:02}:{:02}", secs / 60, secs % 60))
                .size(12)
                .font(Font::MONOSPACE)
                .color(p.danger),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let mut bars_row = row![].spacing(2).align_y(Alignment::Center);
        for level in bars {
            let h = (((level as f32) / 100.0) * 18.0).clamp(3.0, 18.0);
            let accent = p.accent;
            bars_row = bars_row.push(
                container(Space::new(3.0, h))
                    .style(move |_theme| container::Style {
                        background: Some(Background::Color(accent)),
                        border: iced::Border {
                            radius: 1.5.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            );
        }

        meter_row = meter_row.push(bars_row);
        meter_row = meter_row.push(horizontal_space());
        meter_row = meter_row.push(
            button(text("Cancel").size(11))
                .padding([3, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CancelVoiceRecording),
        );
        meter_row = meter_row.push(
            button(text("⏹ Stop -> Stack").size(11))
                .padding([4, 10])
                .style(primary_button(dark, 6.0))
                .on_press(Message::StopVoiceRecording),
        );

        container(meter_row)
            .padding([5, 10])
            .width(Length::Fill)
            .style(chip_box(dark, 8.0))
            .into()
    }

    pub(crate) fn view_top_bar(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let has_mesh_peers = !self.mesh.connected_peers.is_empty()
            || !self.mesh.active_relays_for_us.is_empty()
            || self.mesh.lan_peer_count > 0;
        let net_dot_color = if !self.net_state.online {
            p.danger
        } else if !has_mesh_peers
            || self.net_state.metered
            || (!self.mesh.is_direct_reachable
                && self.mesh.active_relays_for_us.is_empty()
                && self.mesh.lan_peer_count == 0)
        {
            p.warn
        } else {
            p.ok
        };

        let mut mesh_row = row![
            text("●").size(12).color(net_dot_color),
            text(self.mesh.reachability_label.as_str()).size(12),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if self.mesh.relaying_for_others_peers > 0 {
            mesh_row = mesh_row.push(
                container(
                    text(format!("Relaying ({})", self.mesh.relaying_for_others_peers))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.accent),
                )
                .padding([1, 6])
                .style(chip_box(dark, 6.0)),
            );
        }

        let mesh_btn = button(mesh_row)
        .padding([5, 10])
        .style(subtle_button(
            dark,
            self.open_drawer == Some(TopDrawer::Mesh),
            8.0,
        ))
        .on_press(Message::ToggleDrawer(TopDrawer::Mesh));

        let schemas_btn = button(
            text(format!("📚 {} Schemas", self.schemas.len()))
                .size(12)
                .font(Font::MONOSPACE),
        )
        .padding([5, 10])
        .style(subtle_button(dark, false, 8.0))
        .on_press(Message::RunWord(KC_QUERY_SCHEMAS.to_string()));

        let linked_badges: &[PersonaBadgeInfo] = self
            .active_weave_persona_status
            .as_ref()
            .map(|st| st.linked_personas.as_slice())
            .unwrap_or(&[]);

        let active_avatar: Element<'_, Message> = if self.active_persona.is_anonymous {
            text("🕶️").size(16).font(EMOJI_FONT).into()
        } else if self.identity.address == self.active_persona.root_address {
            self.identity
                .avatar_bytes
                .as_ref()
                .and_then(|b| ui_tree::cached_image_for_bytes(b))
                .map(|(handle, _)| {
                    iced_image(handle)
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0))
                        .content_fit(ContentFit::Cover)
                        .into()
                })
                .unwrap_or_else(|| {
                    visual_hash::visual_hash_avatar(&self.active_persona.root_address, 22.0)
                })
        } else {
            visual_hash::visual_hash_avatar(&self.active_persona.root_address, 22.0)
        };

        let display_lbl = if self.active_persona.display_name.trim().is_empty() {
            "Profile"
        } else {
            self.active_persona.display_name.as_str()
        };

        let mut id_pill_row = row![active_avatar, text(display_lbl).size(12)]
            .spacing(6)
            .align_y(Alignment::Center);
        if !linked_badges.is_empty() {
            id_pill_row = id_pill_row.push(text("🔗").size(11).font(EMOJI_FONT).color(p.accent));
            for lp in linked_badges.iter().take(3) {
                let lp_av: Element<'_, Message> = if lp.is_anonymous {
                    text("🕶️").size(12).font(EMOJI_FONT).into()
                } else {
                    visual_hash::visual_hash_avatar(&lp.root_address, 16.0)
                };
                id_pill_row = id_pill_row.push(
                    row![lp_av, text(lp.display_name.as_str()).size(11).color(p.text_muted)]
                        .spacing(3)
                        .align_y(Alignment::Center),
                );
            }
        }
        let identity_content: Element<'_, Message> = id_pill_row.into();

        let identity_btn = button(identity_content)
            .padding([4, 10])
            .style(subtle_button(
                dark,
                self.open_drawer == Some(TopDrawer::Identity),
                14.0,
            ))
            .on_press(Message::ToggleDrawer(TopDrawer::Identity));

        let theme_btn = with_tooltip(
            button(text(if dark { "☀" } else { "☾" }).size(14))
                .padding([5, 9])
                .style(subtle_button(dark, false, 8.0))
                .on_press(Message::ToggleTheme),
            if dark {
                "Switch to light theme"
            } else {
                "Switch to dark theme"
            },
            dark,
        );

        let context_subtitle = match &self.active_weave_id {
            Some(wid) => self
                .weaves
                .iter()
                .find(|w| &w.weave_id == wid)
                .map(|w| format!("{}  ·  {}", w.title, w.provenance))
                .unwrap_or_else(|| wid.clone()),
            None => format!("Local REPL & Stack IDE  ·  {}", self.db_path.display()),
        };

        container(
            row![
                column![
                    selectable_text("Subverse Workbench")
                        .size(16)
                        .color(p.text_primary),
                    selectable_text(context_subtitle)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                ]
                .spacing(1),
                horizontal_space(),
                schemas_btn,
                mesh_btn,
                identity_btn,
                theme_btn,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(panel_box(dark))
        .into()
    }

    pub(crate) fn view_drawer(&self, drawer: TopDrawer) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let content: Element<'_, Message> = match drawer {
            TopDrawer::Mesh => {
                let net_kind = self.net_state.kind.as_deref().unwrap_or("offline");
                let reach_mode = if self.mesh.is_direct_reachable {
                    "Direct (Public)"
                } else {
                    "Relayed (Behind NAT)"
                };
                let lan_suffix = if self.mesh.lan_peer_count > 0 {
                    format!("  ·  LAN Peers: {}", self.mesh.lan_peer_count)
                } else {
                    String::new()
                };
                let metered_suffix = if self.net_state.metered {
                    " (metered)"
                } else {
                    ""
                };

                let mut col = column![
                    row![
                        selectable_text("Network Status")
                            .size(14)
                            .color(p.text_primary),
                        horizontal_space(),
                        button(text("↻ Refresh").size(11))
                            .padding([3, 8])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::RefreshMesh),
                    ]
                    .align_y(Alignment::Center),
                    selectable_text(format!(
                        "{reach_mode}  ·  Link: {net_kind}{metered_suffix}{lan_suffix}"
                    ))
                    .size(12)
                    .color(p.text_muted),
                    selectable_text(format!(
                        "Relaying for us ({}/{})",
                        self.mesh.active_relays_for_us.len(),
                        self.mesh.target_relays_for_us
                    ))
                    .size(12)
                    .color(p.text_primary),
                ]
                .spacing(6);

                if self.mesh.active_relays_for_us.is_empty() {
                    col = col.push(
                        selectable_text("  Reserving relay slot…")
                            .size(11)
                            .color(p.text_muted),
                    );
                } else {
                    for r in &self.mesh.active_relays_for_us {
                        let rtt = r.rtt_ms.map(|ms| format!(" · {ms} ms")).unwrap_or_default();
                        col = col.push(
                            selectable_text(format!(
                                "  ● {} · {}{}",
                                r.host_label, r.transport, rtt
                            ))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(if r.confirmed { p.ok } else { p.warn }),
                        );
                    }
                }

                let donation_txt = if self.mesh.relay_pause_reason.is_none() {
                    let p_cnt = self.mesh.relaying_for_others_peers;
                    let c_cnt = self.mesh.relaying_for_others_circuits;
                    format!(
                        "Relaying for others: Active · {p_cnt} peer{} ({c_cnt} active circuit{})",
                        if p_cnt == 1 { "" } else { "s" },
                        if c_cnt == 1 { "" } else { "s" },
                    )
                } else {
                    format!(
                        "Relaying for others: Auto (AC + Unmetered) · {}",
                        self.mesh.relay_pause_reason.as_deref().unwrap_or("Paused")
                    )
                };
                col = col.push(selectable_text(donation_txt).size(12).color(p.text_muted));

                col = col.push(
                    selectable_text(format!(
                        "Known DHT nodes: {}  ·  Providing: {} streams/files",
                        self.mesh.known_peer_count, self.mesh.provided_count
                    ))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
                );

                if self.mesh.recent_syncs.is_empty() {
                    col = col.push(
                        selectable_text("Active syncs (last 10s): Idle")
                            .size(11)
                            .color(p.text_muted),
                    );
                } else {
                    col = col.push(
                        selectable_text("Active syncs (last 10s):")
                            .size(12)
                            .color(p.text_primary),
                    );
                    for s in &self.mesh.recent_syncs {
                        let arrow = if s.direction == "up" { "↑" } else { "↓" };
                        col = col.push(
                            selectable_text(format!(
                                "  {arrow} {}  ·  {}  ({}s ago)",
                                s.label, s.detail, s.age_secs
                            ))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                        );
                    }
                }

                let toggle_lbl = if self.show_bootstrap_relays {
                    "▾ Bootstrap Relays"
                } else {
                    "▸ Bootstrap Relays"
                };
                col = col.push(
                    button(text(toggle_lbl).size(12))
                        .padding([4, 8])
                        .style(subtle_button(dark, self.show_bootstrap_relays, 6.0))
                        .on_press(Message::ToggleBootstrapRelays),
                );

                if self.show_bootstrap_relays {
                    if self.saved_relays.is_empty() {
                        col = col.push(
                            selectable_text("  Using built-in default relay (none customized yet).")
                                .size(11)
                                .color(p.text_muted),
                        );
                    } else {
                        for r in &self.saved_relays {
                            col = col.push(
                                row![
                                    selectable_text(r.as_str())
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    horizontal_space(),
                                    button(text("Remove").size(11))
                                        .padding([2, 8])
                                        .style(subtle_button(dark, false, 6.0))
                                        .on_press(Message::RemoveSavedRelay(r.clone())),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            );
                        }
                    }
                    col = col.push(
                        row![
                            text_input(
                                "Relay multiaddr (e.g. /dns6/relay.example.org/tcp/41017)",
                                &self.relay_input
                            )
                            .size(12)
                            .font(Font::MONOSPACE)
                            .on_input(Message::RelayInputChanged)
                            .on_submit(Message::ConnectRelay)
                            .width(Length::Fill),
                            button(text("Add Relay").size(12))
                                .padding([6, 12])
                                .style(primary_button(dark, 6.0))
                                .on_press(Message::ConnectRelay),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }

                if let Some(ref note) = self.status_note {
                    col = col.push(selectable_text(note.as_str()).size(11).color(p.ok));
                }
                col.into()
            }

            TopDrawer::Identity => {
                let mut row_actions = row![
                    button(text("🤝 Introduce (QR / URI)").size(12))
                        .padding([5, 12])
                        .style(primary_button(dark, 6.0))
                        .on_press(Message::OpenIntroduceModal),
                    button(text("🔗 Introduce Contacts").size(12))
                        .padding([5, 12])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::OpenBrokerIntroModal(None)),
                    button(text("🔗 Link New Device").size(12))
                        .padding([5, 12])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::Onboarding(OnboardingAction::OpenLinkDeviceModal)),
                    button(text("Inspect `identity` on Stack").size(12))
                        .padding([5, 10])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::RunWord(KC_INSPECT_IDENTITY.to_string())),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if !self.active_persona.is_anonymous {
                    row_actions = row_actions.push(
                        button(text("✏️ Edit Public Profile").size(12))
                            .padding([5, 12])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::OpenEditProfileModal),
                    );
                }

                if let Some(first_pending) = self.pending_intros.first() {
                    row_actions = row_actions.push(
                        button(
                            text(format!("🔗 {} pending intro(s)", self.pending_intros.len()))
                                .size(11)
                                .color(p.accent),
                        )
                        .padding([5, 10])
                        .style(subtle_button(dark, true, 6.0))
                        .on_press(Message::SelectWeave(first_pending.introducer_weave_id.clone())),
                    );
                }

                let mut acting_chips: Vec<Element<'_, Message>> = Vec::new();
                for per in self
                    .personas
                    .iter()
                    .filter(|per| !per.is_anonymous || per.is_active)
                {
                    let chip_lbl = if per.is_anonymous {
                        format!("🕶️ {}", per.display_name)
                    } else {
                        per.display_name.clone()
                    };
                    let chip_base = button(text(chip_lbl).size(11)).padding([4, 9]);
                    let chip_btn = if per.is_active {
                        chip_base.style(primary_button(dark, 6.0))
                    } else {
                        chip_base.style(subtle_button(dark, false, 6.0))
                    }
                    .on_press(Message::SwitchActivePersona(per.root_address.clone()));
                    acting_chips.push(chip_btn.into());
                }
                acting_chips.push(
                    button(text("+ New Persona").size(11))
                        .padding([4, 9])
                        .style(subtle_button(
                            dark,
                            self.onboarding.profile_modal_open
                                && self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew,
                            6.0,
                        ))
                        .on_press(Message::ToggleNewPersonaForm)
                        .into(),
                );
                acting_chips.push(
                    button(text("🕶️ New Anonymous").size(11))
                        .padding([4, 9])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::CreateAnonymousPersona)
                        .into(),
                );
                let acting_bar = row![
                    text("Acting As:").size(12).color(p.text_muted),
                    Row::with_children(acting_chips)
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .wrap(),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let new_persona_row_opt: Option<Element<'_, Message>> = if self.new_persona_form_open {
                    Some(
                        row![
                            text_input("New named persona label…", &self.new_persona_name)
                                .size(12)
                                .width(Length::Fixed(240.0))
                                .on_input(Message::NewPersonaNameChanged)
                                .on_submit(Message::CreateNamedPersonaSubmit),
                            button(text("Create").size(11))
                                .padding([5, 11])
                                .style(primary_button(dark, 6.0))
                                .on_press(Message::CreateNamedPersonaSubmit),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    )
                } else {
                    None
                };

                let unmask_row_opt: Option<Element<'_, Message>> = self
                    .active_weave_persona_status
                    .as_ref()
                    .filter(|st| st.writable_by_active)
                    .and_then(|st| {
                        let owner = st.owner.as_ref()?;
                        let candidates: Vec<&PersonaInfo> = self
                            .personas
                            .iter()
                            .filter(|per| {
                                !per.is_anonymous
                                    && per.root_address != owner.root_address
                                    && !st
                                        .linked_personas
                                        .iter()
                                        .any(|lp| lp.root_address == per.root_address)
                            })
                            .collect();
                        if candidates.is_empty() {
                            return None;
                        }
                        let link_chips: Vec<Element<'_, Message>> = candidates
                            .into_iter()
                            .map(|per| {
                                button(
                                    text(format!("🔗 {}", per.display_name))
                                        .size(11),
                                )
                                .padding([4, 9])
                                .style(subtle_button(dark, false, 6.0))
                                .on_press(Message::UnmaskWeaveAs(per.root_address.clone()))
                                .into()
                            })
                            .collect();
                        Some(
                            row![
                                text("Unmask / Link Persona in this Weave:")
                                    .size(11)
                                    .color(p.text_muted),
                                Row::with_children(link_chips)
                                    .spacing(6)
                                    .align_y(Alignment::Center)
                                    .wrap(),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .into(),
                        )
                    });

                let mut profile_head = row![].spacing(10).align_y(Alignment::Center);
                let photo_handle = self
                    .identity
                    .avatar_bytes
                    .as_ref()
                    .and_then(|b| ui_tree::cached_image_for_bytes(b))
                    .map(|(h, _)| h);
                let has_photo = photo_handle.is_some();
                if let Some(av_handle) = photo_handle {
                    profile_head = profile_head.push(
                        iced_image(av_handle)
                            .width(Length::Fixed(36.0))
                            .height(Length::Fixed(36.0))
                            .content_fit(ContentFit::Cover),
                    );
                }
                profile_head = profile_head.push(visual_hash::visual_hash_badge(
                    &self.identity.address,
                    "Subverse Root ID",
                    if has_photo { 28.0 } else { 38.0 },
                    dark,
                    Message::IdBadge,
                ));
                profile_head = profile_head.push(
                    column![
                        selectable_text(format!(
                            "{}  ({})",
                            self.identity.display_name, self.identity.handle
                        ))
                        .size(14)
                        .color(p.text_primary),
                        selectable_text(
                            "Click badge to copy Root ID · Hold or right-click to inspect"
                        )
                        .size(11)
                        .color(p.text_muted),
                    ]
                    .spacing(1),
                );
                profile_head = profile_head.push(horizontal_space());
                profile_head = profile_head.push(
                    selectable_text(format!(
                        "🛡️ {} Device(s)",
                        self.delegation_info.known_device_count.max(1)
                    ))
                    .size(11)
                    .color(p.ok),
                );

                let mut drawer_col = column![
                    profile_head,
                    selectable_text(self.identity.bio.as_str())
                        .size(12)
                        .color(p.text_muted),
                    acting_bar,
                ]
                .spacing(6);
                if let Some(form_row) = new_persona_row_opt {
                    drawer_col = drawer_col.push(form_row);
                }
                if let Some(unmask_row) = unmask_row_opt {
                    drawer_col = drawer_col.push(unmask_row);
                }
                drawer_col.push(row_actions).into()
            }
        };

        container(content)
            .padding([10, 16])
            .width(Length::Fill)
            .style(card_box(dark, true, 0.0))
            .into()
    }

    pub(crate) fn view_sidebar(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let wb_active = self.active_weave_id.is_none();
        let workbench_btn = button(
            row![
                text(">_").font(Font::MONOSPACE).size(13).color(p.accent),
                text("Local Workbench").size(13),
                horizontal_space(),
                text(format!("{} on stack", self.stack.len()))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(subtle_button(dark, wb_active, 8.0))
        .on_press(Message::FocusWorkbench);

        let visible_weaves: Vec<&WeaveSummary> =
            self.weaves.iter().filter(|w| !w.is_hidden).collect();
        let hidden_weaves: Vec<&WeaveSummary> =
            self.weaves.iter().filter(|w| w.is_hidden).collect();

        let tabs = row![
            button(
                text(format!("Weaves ({})", visible_weaves.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::Weaves,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::Weaves)),
            button(
                text(format!("Schemas ({})", self.schemas.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::Schemas,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::Schemas)),
            button(
                text(format!("History ({})", self.history.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::History,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::History)),
        ]
        .spacing(4);

        let body: Element<'_, Message> = match self.sidebar_tab {
            SidebarTab::Weaves => {
                let mut list = column![].spacing(6);
                let starter_lbl = if self.show_starter_weaves {
                    "− Starter Weaves"
                } else {
                    "+ Starter Weaves"
                };
                let installed_count = self.starter_weaves.iter().filter(|s| s.installed).count();
                list = list.push(
                    button(
                        row![
                            text(starter_lbl).size(12).color(p.text_primary),
                            horizontal_space(),
                            text(format!("{installed_count}/{}", self.starter_weaves.len()))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(p.text_muted),
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(subtle_button(dark, self.show_starter_weaves, 7.0))
                    .on_press(Message::ToggleStarterWeaves),
                );

                if self.show_starter_weaves {
                    let mut catalog_col = column![].spacing(8);
                    let groups: [(&str, &str, fn(&StarterWeaveInfo) -> bool); 3] = [
                        (
                            "INTERACTIVE",
                            "Interactive weaves you send answers or commands to",
                            |s| s.battery_id == "kcats_tutorial",
                        ),
                        (
                            "AUTOMATIC VIEWS",
                            "Read-only live views — populate automatically from chats & followed streams",
                            |s| !matches!(s.battery_id.as_str(), "kcats_tutorial" | "contacts" | "calendar"),
                        ),
                        (
                            "DEVICE SYNC",
                            "Local-only background importers from this device",
                            |s| matches!(s.battery_id.as_str(), "contacts" | "calendar"),
                        ),
                    ];
                    for (group_title, group_sub, pred) in groups {
                        let members: Vec<&StarterWeaveInfo> = self
                            .starter_weaves
                            .iter()
                            .filter(|s| pred(s))
                            .collect();
                        if members.is_empty() {
                            continue;
                        }
                        let mut section_col = column![
                            column![
                                text(group_title)
                                    .size(10)
                                    .font(Font::MONOSPACE)
                                    .color(p.accent),
                                text(group_sub).size(10).color(p.text_muted),
                            ]
                            .spacing(1)
                        ]
                        .spacing(5);
                        for s in members {
                            let action_btn = if s.installed {
                                button(text("Open").size(11))
                                    .padding([3, 8])
                                    .style(subtle_button(dark, true, 5.0))
                                    .on_press(Message::SelectWeave(s.weave_id.clone()))
                            } else {
                                button(text("+ Add").size(11))
                                    .padding([3, 8])
                                    .style(primary_button(dark, 5.0))
                                    .on_press(Message::EnableBatteryWeave(s.battery_id.clone()))
                            };
                            section_col = section_col.push(
                                container(
                                    column![
                                        row![
                                            text(s.icon.as_str()).size(14).font(EMOJI_FONT),
                                            selectable_text(s.title.as_str())
                                                .size(12)
                                                .color(p.text_primary),
                                            horizontal_space(),
                                            action_btn,
                                        ]
                                        .spacing(6)
                                        .align_y(Alignment::Center),
                                        selectable_text(s.description.as_str())
                                            .size(11)
                                            .color(p.text_muted),
                                    ]
                                    .spacing(4),
                                )
                                .padding(8)
                                .width(Length::Fill)
                                .style(card_box(dark, s.installed, 8.0)),
                            );
                        }
                        catalog_col = catalog_col.push(section_col);
                    }
                    list = list.push(catalog_col);
                }

                if visible_weaves.is_empty() && hidden_weaves.is_empty() {
                    list = list.push(
                        container(
                            column![
                                selectable_text("No weaves yet")
                                    .size(14)
                                    .color(p.text_primary),
                                selectable_text(
                                    "Weaves start empty with zero mockups. Connect a Subverse peer over LAN (mDNS) or a Relay Hub, add a Starter Weave above, or run `weave` in the Workbench."
                                )
                                .size(12)
                                .color(p.text_muted),
                                button(text("⇄ Configure Relay / Dial Peer").size(12))
                                    .padding([6, 10])
                                    .style(subtle_button(dark, false, 6.0))
                                    .on_press(Message::ToggleDrawer(TopDrawer::Mesh)),
                            ]
                            .spacing(10),
                        )
                        .padding(12)
                        .width(Length::Fill)
                        .style(card_box(dark, false, 10.0)),
                    );
                } else {
                    for w in visible_weaves {
                        let selected = self.active_weave_id.as_ref() == Some(&w.weave_id);
                        let avatar_el: Element<'_, Message> =
                            if let Some(ref peer_root) = w.peer_root_address {
                                visual_hash::visual_hash_avatar(peer_root, 20.0)
                            } else {
                                text(w.avatar_glyph.as_str()).size(16).font(EMOJI_FONT).into()
                            };
                        let mut title_row = row![
                            avatar_el,
                            text(w.title.as_str()).size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center);
                        if self.personas.len() > 1 {
                            if let Some(owner) = self
                                .weave_persona_statuses
                                .get(&w.weave_id)
                                .and_then(|s| s.owner.as_ref())
                            {
                                let badge_lbl = if owner.is_anonymous {
                                    format!("🕶️ {}", owner.display_name)
                                } else {
                                    owner.display_name.clone()
                                };
                                title_row = title_row.push(
                                    container(text(badge_lbl).size(10).color(p.text_muted))
                                        .padding([1, 5])
                                        .style(chip_box(dark, 6.0)),
                                );
                            }
                        }
                        if w.weave_id != "workspace" {
                            if !w.is_running {
                                title_row = title_row.push(text("⏸").size(12).font(EMOJI_FONT));
                            }
                            if w.is_muted {
                                title_row = title_row.push(text("🔕").size(12).font(EMOJI_FONT));
                            } else if !w.notify_inherited {
                                title_row = title_row.push(text("⚡").size(12).font(EMOJI_FONT));
                            }
                        }
                        let pending_count = self
                            .pending_intros
                            .iter()
                            .filter(|pi| pi.introducer_weave_id == w.weave_id)
                            .count();
                        if pending_count > 0 {
                            title_row = title_row.push(
                                container(text(format!("🔗 {pending_count}")).size(10).color(p.accent))
                                    .padding([1, 5])
                                    .style(chip_box(dark, 6.0)),
                            );
                        }
                        let is_drop_hovered = self.stack_drag.as_ref().is_some_and(|d| d.active)
                            && self.weave_drop_target.as_deref() == Some(w.weave_id.as_str());
                        let weave_btn = button(
                            column![
                                title_row,
                                text(w.preview.as_str()).size(11).color(p.text_muted),
                            ]
                            .spacing(2),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(subtle_button(dark, selected || is_drop_hovered, 8.0))
                        .on_press(Message::SelectWeave(w.weave_id.clone()));

                        let item_el: Element<'_, Message> = if w.has_local_input {
                            mouse_area(weave_btn)
                                .on_enter(Message::WeaveDropTargetEnter(w.weave_id.clone()))
                                .on_exit(Message::WeaveDropTargetExit(w.weave_id.clone()))
                                .into()
                        } else {
                            weave_btn.into()
                        };
                        list = list.push(item_el);
                    }
                    if !hidden_weaves.is_empty() {
                        let hidden_lbl = format!(
                            "{} 👁 Hidden ({})",
                            if self.show_hidden_weaves { "▾" } else { "▸" },
                            hidden_weaves.len()
                        );
                        list = list.push(
                            button(text(hidden_lbl).size(12).color(p.text_muted))
                                .padding([6, 10])
                                .width(Length::Fill)
                                .style(subtle_button(dark, self.show_hidden_weaves, 7.0))
                                .on_press(Message::ToggleHiddenWeaves),
                        );
                        if self.show_hidden_weaves {
                            for hw in hidden_weaves {
                                let selected = self.active_weave_id.as_ref() == Some(&hw.weave_id);
                                let h_avatar_el: Element<'_, Message> =
                                    if let Some(ref peer_root) = hw.peer_root_address {
                                        visual_hash::visual_hash_avatar(peer_root, 18.0)
                                    } else {
                                        text(hw.avatar_glyph.as_str())
                                            .size(14)
                                            .font(EMOJI_FONT)
                                            .into()
                                    };
                                let mut htitle = row![
                                    h_avatar_el,
                                    text(hw.title.as_str()).size(12).color(p.text_primary),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center);
                                if hw.weave_id != "workspace" && !hw.is_running {
                                    htitle = htitle.push(text("⏸").size(11).font(EMOJI_FONT));
                                }
                                list = list.push(
                                    row![
                                        button(htitle)
                                            .padding([6, 8])
                                            .width(Length::Fill)
                                            .style(subtle_button(dark, selected, 6.0))
                                            .on_press(Message::SelectWeave(hw.weave_id.clone())),
                                        button(text("Show").size(11))
                                            .padding([5, 8])
                                            .style(subtle_button(dark, false, 6.0))
                                            .on_press(Message::SetWeaveHidden(
                                                hw.weave_id.clone(),
                                                false,
                                            )),
                                    ]
                                    .spacing(4)
                                    .align_y(Alignment::Center),
                                );
                            }
                        }
                    }
                }
                scrollable(list).height(Length::Fill).into()
            }

            SidebarTab::Schemas => {
                let q = self.schema_filter.trim().to_lowercase();
                let mut list = column![].spacing(5);
                for s in &self.schemas {
                    if !q.is_empty()
                        && !s.name.to_lowercase().contains(&q)
                        && !s.description.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let cmd = schema_inspect_kcats(&s.name);
                    let desc_short: String = if s.description.chars().count() > 68 {
                        let d: String = s.description.chars().take(65).collect();
                        format!("{d}…")
                    } else {
                        s.description.clone()
                    };
                    list = list.push(
                        button(
                            column![
                                row![
                                    text(s.name.as_str())
                                        .size(13)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                    horizontal_space(),
                                    text("inspect →").size(10).color(p.text_muted),
                                ]
                                .align_y(Alignment::Center),
                                text(desc_short).size(11).color(p.text_muted),
                            ]
                            .spacing(2),
                        )
                        .padding([7, 9])
                        .width(Length::Fill)
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::RunWord(cmd)),
                    );
                }

                column![
                    text_input("Filter core NodeType schemas…", &self.schema_filter)
                        .size(12)
                        .on_input(Message::SchemaFilterChanged),
                    scrollable(list).height(Length::Fill),
                ]
                .spacing(8)
                .height(Length::Fill)
                .into()
            }

            SidebarTab::History => {
                if self.history.is_empty() {
                    text("No commands evaluated yet.")
                        .size(12)
                        .color(p.text_muted)
                        .into()
                } else {
                    let mut list = column![].spacing(6);
                    for entry in self.history.iter().rev() {
                        list = list.push(
                            container(
                                column![
                                    selectable_text(entry.action_label.as_str())
                                        .size(11)
                                        .color(p.text_muted),
                                    selectable_text(entry.kcats_source.as_str())
                                        .size(12)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_primary),
                                    row![
                                        button(text("↳ Editor").size(11))
                                            .padding([2, 7])
                                            .style(subtle_button(dark, false, 5.0))
                                            .on_press(Message::LoadEditorText(
                                                entry.kcats_source.clone()
                                            )),
                                        button(text("▶ Re-run").size(11))
                                            .padding([2, 7])
                                            .style(subtle_button(dark, false, 5.0))
                                            .on_press(Message::RunWord(entry.kcats_source.clone())),
                                    ]
                                    .spacing(6),
                                ]
                                .spacing(4),
                            )
                            .padding(8)
                            .width(Length::Fill)
                            .style(card_box(dark, false, 8.0)),
                        );
                    }
                    scrollable(list).height(Length::Fill).into()
                }
            }
        };

        container(
            column![workbench_btn, horizontal_rule(1), tabs, body]
                .spacing(8)
                .height(Length::Fill),
        )
        .padding(10)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    pub(crate) fn view_inspector(&self) -> Element<'_, Message> {
        if let Some(ref wid) = self.active_weave_id {
            return self.view_weave_and_inspector(wid);
        }
        self.view_stack_inspector_canvas()
    }

}

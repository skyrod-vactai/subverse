use crate::theme::{
    card_box, chip_box, hue_to_color, message_bubble_box, primary_button, subtle_button,
    txt as text, with_tooltip, Palette, EMOJI_FONT,
};
use iced::widget::{button, column, container, horizontal_space, image, row, scrollable};
use iced::{Alignment, ContentFit, Element, Font, Length};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use subverse_core::{CollectionMode, UiKind, UiNode, UiTree};

#[derive(Clone)]
struct CachedImage {
    handle: image::Handle,
    dimensions: (u32, u32),
}

static IMAGE_CACHE: OnceLock<Mutex<HashMap<u64, Option<CachedImage>>>> = OnceLock::new();

/// Decodes dimensions once and caches an `iced::widget::image::Handle` keyed by `(len, bytes)`
/// so `view()` frames reuse the same GPU texture ID without reallocating or re-decoding.
pub fn cached_image_for_bytes(bytes: &[u8]) -> Option<(image::Handle, (u32, u32))> {
    if bytes.is_empty() {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.len().hash(&mut hasher);
    bytes.hash(&mut hasher);
    let key = hasher.finish();

    let cache = IMAGE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(entry) = guard.get(&key) {
            return entry.as_ref().map(|c| (c.handle.clone(), c.dimensions));
        }
    }

    let decoded = ::image::io::Reader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map(|dimensions| CachedImage {
            handle: image::Handle::from_bytes(bytes.to_vec()),
            dimensions,
        });

    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(key, decoded.clone());
    }
    decoded.map(|c| (c.handle, c.dimensions))
}

#[derive(Debug, Clone)]
pub enum UiAction {
    TapHandle(String),
    DrillDown {
        kcats_expr: Option<String>,
        item_handle: Option<String>,
    },
    LoadSnippet(String),
    PayInvoice(String),
    SetCollectionMode { node_id: u32, mode: CollectionMode },
    OpenImage { title: String, bytes: Vec<u8> },
    OpenIntroAcceptModal {
        invite_id: String,
        introducer_name: String,
        subject_address: String,
        subject_display_name: String,
    },
    IgnoreIntro(String),
}

pub fn render_ui_tree<'a>(
    tree: &'a UiTree,
    mode_overrides: &'a HashMap<u32, CollectionMode>,
    dark: bool,
) -> Element<'a, UiAction> {
    let root_idx = tree.root as usize;
    if let Some(root_node) = tree.nodes.get(root_idx) {
        render_ui_node(tree, root_node, mode_overrides, dark, false)
    } else {
        text("Empty value").size(13).into()
    }
}

fn render_ui_node<'a>(
    tree: &'a UiTree,
    node: &'a UiNode,
    mode_overrides: &'a HashMap<u32, CollectionMode>,
    dark: bool,
    in_grid: bool,
) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let highlighted = node.on_stack || node.sealed_in_tos_stream;

    match &node.kind {
        UiKind::Text { value, monospace } => {
            let mut t = text(value.as_str()).size(14).color(p.text_primary);
            if *monospace {
                t = t.font(Font::MONOSPACE);
            }
            t.into()
        }

        UiKind::Number { value } => text(value.as_str())
            .size(14)
            .font(Font::MONOSPACE)
            .color(p.accent)
            .into(),

        UiKind::Bool { value } => row![
            text(if *value { "✅" } else { "🔳" })
                .size(14)
                .font(EMOJI_FONT),
            text(if *value { "true" } else { "false" })
                .size(13)
                .font(Font::MONOSPACE)
                .color(if *value { p.ok } else { p.text_muted }),
        ]
        .spacing(5)
        .align_y(Alignment::Center)
        .into(),

        UiKind::Money { amount_display, .. } => text(amount_display.as_str())
            .size(15)
            .font(Font::MONOSPACE)
            .color(p.ok)
            .into(),

        UiKind::Timestamp { display, .. } => {
            text(display.as_str()).size(12).color(p.text_muted).into()
        }

        UiKind::Location { address, .. } => container(
            row![
                text("📍").size(16).font(EMOJI_FONT),
                text(address.as_str()).size(13).color(p.text_primary)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .width(Length::Fill)
        .style(card_box(dark, false, 10.0))
        .into(),

        UiKind::Audio {
            title,
            duration_secs,
            ..
        } => {
            let dur = duration_secs
                .map(|s| format!(" · {:02}:{:02}", s / 60, s % 60))
                .unwrap_or_default();
            container(
                row![
                    text("🎵").size(16).font(EMOJI_FONT),
                    text(format!("{title}{dur}")).size(13).color(p.text_primary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(card_box(dark, false, 10.0))
            .into()
        }

        UiKind::Video {
            title,
            duration_secs,
            ..
        } => {
            let dur = duration_secs
                .map(|s| format!(" · {:02}:{:02}", s / 60, s % 60))
                .unwrap_or_default();
            container(
                row![
                    text("🎬").size(16).font(EMOJI_FONT),
                    text(format!("{title}{dur}")).size(13).color(p.text_primary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(card_box(dark, false, 10.0))
            .into()
        }

        UiKind::Image {
            alt,
            size_bytes,
            author,
            reshare_allowed,
            preview_bytes,
            ..
        } => {
            let mut body = column![].spacing(8);
            let mut meta_parts: Vec<String> = Vec::new();
            if let Some(a) = author {
                if !a.is_empty() {
                    meta_parts.push(a.clone());
                }
            }
            if let Some(sz) = size_bytes {
                meta_parts.push(format_bytes(*sz));
            }

            if let Some((bytes, (handle, (w, h)))) = preview_bytes
                .as_deref()
                .and_then(|b| cached_image_for_bytes(b).map(|c| (b, c)))
            {
                if w > 0 && h > 0 {
                    meta_parts.push(format!("{w}×{h}"));
                }
                let display_h = if in_grid {
                    170.0
                } else if w < 64 && h < 64 {
                    140.0
                } else {
                    (340.0 * (h as f32 / w.max(1) as f32)).clamp(140.0, 280.0)
                };
                let img_frame = container(
                    image(handle)
                        .width(Length::Fill)
                        .height(Length::Fixed(display_h))
                        .content_fit(ContentFit::Contain),
                )
                .padding(4)
                .width(Length::Fill)
                .style(chip_box(dark, 8.0));

                body = body.push(with_tooltip(
                    button(img_frame)
                        .padding(0)
                        .width(Length::Fill)
                        .style(subtle_button(dark, false, 8.0))
                        .on_press(UiAction::OpenImage {
                            title: alt.clone(),
                            bytes: bytes.to_vec(),
                        }),
                    "Click to view full size (pan & zoom)",
                    dark,
                ));
            } else {
                let (icon, status_msg) = if !reshare_allowed {
                    ("🔒", "Encrypted image (key withheld)")
                } else {
                    ("⏳", "Syncing image stream…")
                };
                body = body.push(
                    container(
                        row![
                            text(icon).size(16).font(EMOJI_FONT),
                            text(status_msg).size(12).color(p.text_muted),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([12, 14])
                    .width(Length::Fill)
                    .style(chip_box(dark, 8.0)),
                );
            }

            if !reshare_allowed {
                meta_parts.push("🔒 Eyes-only".to_string());
            }

            let mut info_col = column![text(alt.as_str()).size(14).color(p.text_primary)].spacing(2);
            if !meta_parts.is_empty() {
                info_col = info_col.push(text(meta_parts.join(" · ")).size(12).color(p.text_muted));
            }

            let mut footer = row![
                text("🖼️").size(17).font(EMOJI_FONT),
                info_col,
                horizontal_space()
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some(ref h) = node.item_handle {
                footer = footer.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }

            body = body.push(footer);
            container(body)
                .padding(10)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 12.0))
                .into()
        }

        UiKind::Program { code } => {
            let mut actions = row![button(text("↳ Editor").size(12))
                .padding([4, 8])
                .style(subtle_button(dark, false, 6.0))
                .on_press(UiAction::LoadSnippet(code.clone()))]
            .spacing(6)
            .align_y(Alignment::Center);

            if let Some(ref h) = node.item_handle {
                actions = actions.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }

            container(
                row![
                    text(code.as_str())
                        .size(13)
                        .font(Font::MONOSPACE)
                        .color(p.text_primary)
                        .width(Length::Fill),
                    actions,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(card_box(dark, highlighted, 10.0))
            .into()
        }

        UiKind::Message {
            author_name,
            is_own,
            sent_at_display,
            content_node,
            ..
        } => {
            let inner = tree
                .nodes
                .get(*content_node as usize)
                .map(|n| render_ui_node(tree, n, mode_overrides, dark, false))
                .unwrap_or_else(|| text("").into());

            let bubble = container(inner)
                .padding([8, 12])
                .width(Length::Shrink)
                .max_width(520.0)
                .style(message_bubble_box(dark, *is_own));

            if *is_own {
                let mut msg_col = column![bubble].spacing(3).align_x(Alignment::End);
                if !sent_at_display.is_empty() {
                    msg_col = msg_col.push(
                        container(text(sent_at_display.as_str()).size(10).color(p.text_muted))
                            .padding([0, 4]),
                    );
                }
                container(msg_col)
                    .width(Length::Fill)
                    .align_x(Alignment::End)
                    .into()
            } else {
                let mut msg_col = column![].spacing(3).align_x(Alignment::Start);
                if !author_name.is_empty() || !sent_at_display.is_empty() {
                    let mut meta_row = row![].spacing(6).align_y(Alignment::Center);
                    if !author_name.is_empty() {
                        meta_row =
                            meta_row.push(text(author_name.as_str()).size(11).color(p.accent));
                    }
                    if !sent_at_display.is_empty() {
                        meta_row = meta_row
                            .push(text(sent_at_display.as_str()).size(10).color(p.text_muted));
                    }
                    msg_col = msg_col.push(container(meta_row).padding([0, 4]));
                }
                msg_col = msg_col.push(bubble);
                container(msg_col)
                    .width(Length::Fill)
                    .align_x(Alignment::Start)
                    .into()
            }
        }

        UiKind::PipeView {
            label,
            direction,
            hint,
        } => container(
            column![
                row![
                    text(format!("⇄ Pipe ({direction}) · {label}"))
                        .size(14)
                        .color(p.accent),
                ]
                .spacing(6),
                text(hint.as_str()).size(12).color(p.text_muted),
            ]
            .spacing(4),
        )
        .padding(10)
        .width(Length::Fill)
        .style(card_box(dark, true, 10.0))
        .into(),

        UiKind::StreamView {
            stream_id,
            title,
            total_bytes,
            substreams,
        } => {
            let short_id = if stream_id.len() > 14 {
                format!("{}…", &stream_id[..14])
            } else {
                stream_id.clone()
            };
            let header = row![
                column![
                    text(format!("🌊 {title}")).size(14).color(p.text_primary),
                    text(format!("id: {short_id}"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                ]
                .spacing(2),
                horizontal_space(),
                text(format!(
                    "Append-only · {} items · {}",
                    substreams.len(),
                    format_bytes(*total_bytes)
                ))
                .size(12)
                .color(p.text_muted),
            ]
            .align_y(Alignment::Center);

            let mut col = column![header].spacing(8);
            for sub in substreams {
                let mut item_row = row![].spacing(8).align_y(Alignment::Center);
                if let Some(ref bytes) = sub.preview_bytes {
                    if let Some(thumb) = clickable_thumbnail(bytes, sub.title.clone(), 52.0, dark) {
                        item_row = item_row.push(thumb);
                    }
                }
                let mut meta = format!("By {}", sub.author);
                if sub.size_bytes > 0 {
                    meta.push_str(&format!(" · {}", format_bytes(sub.size_bytes)));
                }
                item_row = item_row.push(
                    column![
                        text(sub.title.as_str()).size(13).color(p.text_primary),
                        text(meta).size(11).color(p.text_muted),
                    ]
                    .spacing(1),
                );
                item_row = item_row.push(horizontal_space());
                if !sub.include_key {
                    item_row = item_row.push(text("🔒 Key withheld").size(11).color(p.warn));
                }
                col = col.push(
                    container(item_row)
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(chip_box(dark, 8.0)),
                );
            }

            container(col)
                .padding(12)
                .width(Length::Fill)
                .style(card_box(dark, true, 12.0))
                .into()
        }

        UiKind::Invoice {
            invoice_id,
            fiat_display,
            sats,
            memo,
            shipping_address,
            paid,
            ..
        } => {
            let status_txt = if *paid { "✓ Paid" } else { "Unpaid" };
            let mut col = column![
                row![
                    text("⚡ Lightning Invoice").size(14).color(p.text_primary),
                    horizontal_space(),
                    text(status_txt)
                        .size(12)
                        .color(if *paid { p.ok } else { p.warn }),
                ]
                .align_y(Alignment::Center),
                row![
                    text("Total").size(13).color(p.text_muted),
                    horizontal_space(),
                    text(format!("{fiat_display} ({sats} sats)"))
                        .size(14)
                        .font(Font::MONOSPACE)
                        .color(p.text_primary),
                ],
            ]
            .spacing(6);

            if !memo.is_empty() {
                col = col.push(text(memo.as_str()).size(12).color(p.text_muted));
            }
            if let Some(addr) = shipping_address {
                if !addr.is_empty() {
                    col = col.push(text(format!("Ship to: {addr}")).size(12).color(p.text_muted));
                }
            }
            if !paid {
                col = col.push(
                    button(text(format!("Pay {fiat_display} →")).size(13))
                        .padding([6, 14])
                        .style(primary_button(dark, 8.0))
                        .on_press(UiAction::PayInvoice(invoice_id.clone())),
                );
            }

            container(col)
                .padding(12)
                .width(Length::Fill)
                .style(card_box(dark, !paid, 12.0))
                .into()
        }

        UiKind::IntroInvite {
            invite_id,
            introducer_name,
            subject_address,
            subject_display_name,
            status,
            ..
        } => {
            let short_subj = if subject_address.len() > 14 {
                format!("{}…", &subject_address[..14])
            } else {
                subject_address.clone()
            };
            let is_pending = status == "pending";
            let status_badge = match status.as_str() {
                "accepted" => ("✓ Accepted", p.ok),
                "ignored" => ("Ignored", p.text_muted),
                _ => ("Pending", p.accent),
            };
            let mut col = column![
                row![
                    text(format!(
                        "🔗 {} wants to introduce you to {}",
                        introducer_name, subject_display_name
                    ))
                    .size(14)
                    .color(p.text_primary),
                    horizontal_space(),
                    text(status_badge.0).size(12).color(status_badge.1),
                ]
                .align_y(Alignment::Center),
                text(format!("Subverse ID: {short_subj}"))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
            ]
            .spacing(6);

            if is_pending {
                col = col.push(
                    row![
                        button(text("Accept Introduction…").size(12))
                            .padding([5, 12])
                            .style(primary_button(dark, 7.0))
                            .on_press(UiAction::OpenIntroAcceptModal {
                                invite_id: invite_id.clone(),
                                introducer_name: introducer_name.clone(),
                                subject_address: subject_address.clone(),
                                subject_display_name: subject_display_name.clone(),
                            }),
                        button(text("Ignore").size(12))
                            .padding([5, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(UiAction::IgnoreIntro(invite_id.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }

            container(col)
                .padding(12)
                .width(Length::Fill)
                .style(card_box(dark, is_pending, 12.0))
                .into()
        }

        UiKind::AssociationCard {
            type_label,
            title,
            metric_node,
            media_node,
            description,
            fields,
        } => {
            let mut top_left = row![].spacing(10).align_y(Alignment::Center);
            if let Some(m_idx) = metric_or_media_node(*media_node, tree) {
                if let UiKind::Image {
                    preview_bytes: Some(ref bytes),
                    ref alt,
                    ..
                } = m_idx.kind
                {
                    let modal_title = title.clone().unwrap_or_else(|| alt.clone());
                    if let Some(thumb) = clickable_thumbnail(bytes, modal_title, 52.0, dark) {
                        top_left = top_left.push(thumb);
                    }
                }
            }

            let heading = title
                .as_deref()
                .or(type_label.as_deref())
                .unwrap_or("Association");
            let mut title_col = column![].spacing(2);
            let mut heading_row = row![text(heading).size(14).color(p.text_primary)]
                .spacing(8)
                .align_y(Alignment::Center);
            if let (Some(_), Some(t_lbl)) = (title.as_deref(), type_label.as_deref()) {
                heading_row = heading_row.push(
                    container(text(t_lbl).size(11).font(Font::MONOSPACE).color(p.accent))
                        .padding([2, 6])
                        .style(chip_box(dark, 5.0)),
                );
            }
            title_col = title_col.push(heading_row);
            if let Some(desc) = description {
                if !desc.is_empty() {
                    title_col = title_col.push(text(desc.as_str()).size(12).color(p.text_muted));
                }
            }
            top_left = top_left.push(title_col);

            let mut top_right = row![].spacing(8).align_y(Alignment::Center);
            if let Some(metric) = metric_or_media_node(*metric_node, tree) {
                top_right = top_right.push(render_ui_node(tree, metric, mode_overrides, dark, false));
            }
            if let Some(ref h) = node.item_handle {
                top_right = top_right.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }

            let mut card_col = column![row![top_left, horizontal_space(), top_right]
                .spacing(8)
                .align_y(Alignment::Center)]
            .spacing(8);

            if !fields.is_empty() {
                let mut field_rows = column![].spacing(4);
                let mut scalar_chips = Vec::new();
                for f in fields {
                    if let Some(val_node) = tree.nodes.get(f.value_node as usize) {
                        if let Some(preview) = scalar_preview(val_node) {
                            scalar_chips.push((f.key.as_str(), preview));
                        } else {
                            field_rows = field_rows.push(
                                column![
                                    text(format!("{}:", f.key))
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    render_ui_node(tree, val_node, mode_overrides, dark, false),
                                ]
                                .spacing(3),
                            );
                        }
                    }
                }

                for chunk in scalar_chips.chunks(3) {
                    let mut r = row![].spacing(6).align_y(Alignment::Center);
                    for (k, v) in chunk {
                        r = r.push(
                            container(
                                row![
                                    text(format!("{k}:"))
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    text(v.clone()).size(12).color(p.text_primary),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([3, 7])
                            .style(chip_box(dark, 6.0)),
                        );
                    }
                    field_rows = field_rows.push(r);
                }

                card_col = card_col.push(field_rows);
            }

            container(card_col)
                .padding(10)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 10.0))
                .into()
        }

        UiKind::KeyValueCard {
            type_label,
            type_hue,
            subtitle,
            is_error,
            rows,
            truncated_count,
        } => {
            let badge_color = if *is_error {
                p.danger
            } else {
                hue_to_color(*type_hue, dark)
            };
            let mut header_left = row![
                container(
                    text(type_label)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(badge_color),
                )
                .padding([2, 8])
                .style(chip_box(dark, 6.0)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some(sub) = subtitle {
                header_left = header_left.push(
                    text(sub)
                        .size(13)
                        .color(if *is_error { p.danger } else { p.text_primary }),
                );
            }

            let mut header = row![header_left, horizontal_space()]
                .spacing(8)
                .align_y(Alignment::Center);
            if let Some(ref h) = node.item_handle {
                header = header.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }

            let mut body_rows = column![].spacing(6).width(Length::Fill);
            for r in rows {
                let Some(val_node) = tree.nodes.get(r.value_node as usize) else {
                    continue;
                };
                let is_pure_emoji_key =
                    !r.key.is_ascii() && !r.key.chars().any(|c| c.is_ascii_alphanumeric());
                let key_text = text(&r.key)
                    .size(if is_pure_emoji_key { 15 } else { 12 })
                    .font(if is_pure_emoji_key {
                        EMOJI_FONT
                    } else {
                        Font::MONOSPACE
                    })
                    .color(p.text_muted);
                let key_cell = container(key_text).width(Length::Fixed(116.0));

                let val_el = render_ui_node(tree, val_node, mode_overrides, dark, false);
                let is_compact_val = matches!(
                    val_node.kind,
                    UiKind::DrilldownRef { .. }
                        | UiKind::Text { .. }
                        | UiKind::Number { .. }
                        | UiKind::Bool { .. }
                        | UiKind::BytesView { .. }
                );
                let val_col: Element<'a, UiAction> = if let Some(ref hint) = r.preview_hint {
                    if is_compact_val {
                        row![
                            val_el,
                            text(hint).size(11).color(p.text_muted).width(Length::Fill),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .into()
                    } else {
                        column![val_el, text(hint).size(11).color(p.text_muted)]
                            .spacing(3)
                            .width(Length::Fill)
                            .into()
                    }
                } else {
                    container(val_el).width(Length::Fill).into()
                };

                body_rows = body_rows.push(
                    row![key_cell, val_col]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(Length::Fill),
                );
            }

            if *truncated_count > 0 {
                body_rows = body_rows.push(
                    text(format!("… +{truncated_count} more entries"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                );
            }

            let card_col = column![header, body_rows].spacing(8).width(Length::Fill);
            container(card_col)
                .padding(10)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 10.0))
                .into()
        }

        UiKind::DrilldownRef {
            type_name,
            type_hue,
            summary,
            drill_kcats,
        } => {
            let tag_color = hue_to_color(*type_hue, dark);
            let pill = button(
                row![
                    text(format!("[{type_name}]"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(tag_color),
                    text(summary).size(12).color(p.text_primary),
                    text("↗").size(12).color(p.accent),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([3, 8])
            .style(subtle_button(dark, false, 6.0))
            .on_press(UiAction::DrillDown {
                kcats_expr: drill_kcats.clone(),
                item_handle: node.item_handle.clone(),
            });

            let tip = match drill_kcats {
                Some(expr) => format!("Push onto stack: {expr}"),
                None => "Push onto stack".to_string(),
            };
            with_tooltip(pill, tip, dark)
        }

        UiKind::BytesView { byte_len, preview } => {
            let mut r = row![
                container(
                    text(format_bytes(*byte_len))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.accent),
                )
                .padding([2, 7])
                .style(chip_box(dark, 6.0)),
                text(preview)
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(p.text_primary)
                    .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(ref h) = node.item_handle {
                r = r.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            container(r)
                .padding([5, 8])
                .width(Length::Fill)
                .style(chip_box(dark, 6.0))
                .into()
        }

        UiKind::CollectionView {
            default_mode,
            supports_table,
            table_columns,
            items,
            is_set,
            truncated_count,
        } => {
            let active_mode = mode_overrides
                .get(&node.id)
                .copied()
                .unwrap_or(*default_mode);

            let mut outer = column![].spacing(8).width(Length::Fill);

            if items.len() >= 2 || *is_set || *truncated_count > 0 {
                let mut mode_bar = row![].spacing(6).align_y(Alignment::Center);
                if items.len() >= 2 {
                    mode_bar = mode_bar.push(
                        button(text("List").size(11))
                            .padding([3, 9])
                            .style(subtle_button(
                                dark,
                                active_mode == CollectionMode::List,
                                6.0,
                            ))
                            .on_press(UiAction::SetCollectionMode {
                                node_id: node.id,
                                mode: CollectionMode::List,
                            }),
                    );
                    mode_bar = mode_bar.push(
                        button(text("Grid").size(11))
                            .padding([3, 9])
                            .style(subtle_button(
                                dark,
                                active_mode == CollectionMode::Grid,
                                6.0,
                            ))
                            .on_press(UiAction::SetCollectionMode {
                                node_id: node.id,
                                mode: CollectionMode::Grid,
                            }),
                    );
                    if *supports_table {
                        mode_bar = mode_bar.push(
                            button(text("Table").size(11))
                                .padding([3, 9])
                                .style(subtle_button(
                                    dark,
                                    active_mode == CollectionMode::Table,
                                    6.0,
                                ))
                                .on_press(UiAction::SetCollectionMode {
                                    node_id: node.id,
                                    mode: CollectionMode::Table,
                                }),
                        );
                    }
                }

                let count_label = if *is_set {
                    format!("Set · {} items", items.len())
                } else {
                    format!("{} items", items.len())
                };
                let mut top = row![
                    text(count_label)
                        .size(12)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    horizontal_space(),
                    mode_bar,
                ]
                .align_y(Alignment::Center);

                if let Some(ref h) = node.item_handle {
                    top = top.push(plus_stack_button(
                        h,
                        node.on_stack,
                        node.sealed_in_tos_stream,
                        dark,
                    ));
                }
                outer = outer.push(top);
            }

            match active_mode {
                CollectionMode::Table if *supports_table => {
                    outer = outer.push(render_comparison_table(tree, table_columns, items, dark));
                }
                CollectionMode::Grid => {
                    let mut grid_col = column![].spacing(8);
                    for pair in items.chunks(2) {
                        let mut r = row![].spacing(8);
                        for child_id in pair {
                            if let Some(child_node) = tree.nodes.get(*child_id as usize) {
                                r = r.push(
                                    container(render_ui_node(
                                        tree,
                                        child_node,
                                        mode_overrides,
                                        dark,
                                        true,
                                    ))
                                    .width(Length::FillPortion(1)),
                                );
                            }
                        }
                        if pair.len() == 1 {
                            r = r.push(container(text("")).width(Length::FillPortion(1)));
                        }
                        grid_col = grid_col.push(r);
                    }
                    outer = outer.push(grid_col);
                }
                _ => {
                    if items.is_empty() {
                        outer = outer.push(
                            text(if *is_set {
                                "Empty set"
                            } else {
                                "Empty list 🔳"
                            })
                            .size(13)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                        );
                    } else {
                        let mut list_col = column![].spacing(6);
                        for (idx, child_id) in items.iter().enumerate() {
                            if let Some(child_node) = tree.nodes.get(*child_id as usize) {
                                let child_el = render_ui_node(
                                    tree,
                                    child_node,
                                    mode_overrides,
                                    dark,
                                    false,
                                );
                                if *is_set {
                                    list_col = list_col.push(child_el);
                                } else {
                                    list_col = list_col.push(
                                        row![
                                            text(format!("[{idx}]"))
                                                .size(11)
                                                .font(Font::MONOSPACE)
                                                .color(p.text_muted)
                                                .width(Length::Fixed(38.0)),
                                            container(child_el).width(Length::Fill),
                                        ]
                                        .spacing(6)
                                        .align_y(Alignment::Center),
                                    );
                                }
                            }
                        }
                        outer = outer.push(list_col);
                    }
                }
            }

            if *truncated_count > 0 {
                outer = outer.push(
                    text(format!("… +{truncated_count} more items"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                );
            }

            outer.into()
        }
    }
}

fn render_comparison_table<'a>(
    tree: &'a UiTree,
    table_columns: &'a [String],
    items: &'a [u32],
    dark: bool,
) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let mut table_rows = column![].spacing(6);

    // Header row: Item title + columns
    let mut header = row![container(
        text("Item")
            .size(12)
            .font(Font::MONOSPACE)
            .color(p.accent)
    )
    .width(Length::Fixed(180.0))]
    .spacing(12);

    let extra_cols: Vec<&String> = table_columns
        .iter()
        .filter(|c| c.as_str() != "name" && c.as_str() != "title")
        .collect();

    for col_name in &extra_cols {
        header = header.push(
            container(
                text(col_name.as_str())
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(p.accent),
            )
            .width(Length::Fixed(180.0)),
        );
    }
    header = header.push(container(text("")).width(Length::Fixed(52.0)));
    table_rows = table_rows.push(header);

    for item_id in items {
        let Some(item_node) = tree.nodes.get(*item_id as usize) else {
            continue;
        };
        let UiKind::AssociationCard {
            ref title,
            ref type_label,
            ref metric_node,
            ref description,
            ref fields,
            ..
        } = item_node.kind
        else {
            continue;
        };

        let row_title = title
            .as_deref()
            .or(type_label.as_deref())
            .unwrap_or("Record");
        let mut r = row![container(text(row_title).size(12).color(p.text_primary))
            .width(Length::Fixed(180.0))]
        .spacing(12)
        .align_y(Alignment::Center);

        for col_name in &extra_cols {
            let cell_val = if col_name.as_str() == "description" {
                description.clone().unwrap_or_else(|| "—".to_string())
            } else if col_name.as_str() == "price" {
                metric_node
                    .and_then(|idx| tree.nodes.get(idx as usize))
                    .and_then(scalar_preview)
                    .unwrap_or_else(|| "—".to_string())
            } else {
                fields
                    .iter()
                    .find(|f| &f.key == *col_name)
                    .and_then(|f| tree.nodes.get(f.value_node as usize))
                    .and_then(scalar_preview)
                    .unwrap_or_else(|| "—".to_string())
            };

            r = r.push(
                container(text(cell_val).size(12).color(p.text_muted))
                    .width(Length::Fixed(180.0)),
            );
        }

        if let Some(ref h) = item_node.item_handle {
            r = r.push(plus_stack_button(
                h,
                item_node.on_stack,
                item_node.sealed_in_tos_stream,
                dark,
            ));
        }
        table_rows = table_rows.push(
            container(r)
                .padding([6, 8])
                .style(chip_box(dark, 6.0)),
        );
    }

    container(
        scrollable(table_rows).direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::default(),
        )),
    )
    .padding(10)
    .width(Length::Fill)
    .style(card_box(dark, false, 10.0))
    .into()
}

fn clickable_thumbnail<'a>(
    bytes: &[u8],
    title: String,
    size_px: f32,
    dark: bool,
) -> Option<Element<'a, UiAction>> {
    let (handle, _dims) = cached_image_for_bytes(bytes)?;
    Some(with_tooltip(
        button(
            image(handle)
                .width(Length::Fixed(size_px))
                .height(Length::Fixed(size_px))
                .content_fit(ContentFit::Cover),
        )
        .padding(0)
        .style(subtle_button(dark, false, 6.0))
        .on_press(UiAction::OpenImage {
            title,
            bytes: bytes.to_vec(),
        }),
        "Click to view full size (pan & zoom)",
        dark,
    ))
}

fn plus_stack_button<'a>(
    handle: &str,
    on_stack: bool,
    sealed: bool,
    dark: bool,
) -> Element<'a, UiAction> {
    let label = if sealed {
        "✓ Sealed"
    } else if on_stack {
        "✓ Stack"
    } else {
        "+ Stack"
    };
    button(text(label).size(11).font(Font::MONOSPACE))
        .padding([3, 8])
        .style(subtle_button(dark, on_stack || sealed, 6.0))
        .on_press(UiAction::TapHandle(handle.to_string()))
        .into()
}

fn metric_or_media_node(idx_opt: Option<u32>, tree: &UiTree) -> Option<&UiNode> {
    let idx = idx_opt? as usize;
    tree.nodes.get(idx)
}

fn scalar_preview(node: &UiNode) -> Option<String> {
    match &node.kind {
        UiKind::Text { value, .. } => {
            if value.chars().count() <= 48 {
                Some(value.clone())
            } else {
                let short: String = value.chars().take(45).collect();
                Some(format!("{short}…"))
            }
        }
        UiKind::Number { value } => Some(value.clone()),
        UiKind::Bool { value } => Some(if *value {
            "true".to_string()
        } else {
            "false".to_string()
        }),
        UiKind::Money { amount_display, .. } => Some(amount_display.clone()),
        UiKind::Timestamp { display, .. } => Some(display.clone()),
        _ => None,
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

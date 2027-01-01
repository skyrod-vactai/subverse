use crate::selectable_text::{selectable_rich_text, selectable_text};
use crate::theme::{
    card_box, chip_box, hue_to_color, jittered_stack_icon, message_bubble_box, primary_button,
    subtle_button, txt as text, view_mode_icon, with_tooltip, Palette, EMOJI_FONT,
};
use crate::visual_hash::{copy_id_chip, visual_hash_badge, IdBadgeAction};
use iced::font::{Style as FontStyle, Weight as FontWeight};
use iced::mouse;
use iced::widget::text::LineHeight;
use iced::widget::{
    button, canvas, column, container, horizontal_rule, horizontal_space, image, mouse_area, row,
    scrollable, span, text_input, Canvas,
};
use iced::alignment::Horizontal;
use iced::{Alignment, Border, Color, ContentFit, Element, Font, Length, Padding, Point, Rectangle, Size};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use subverse_core::{
    CollectionMode, MdAnchor, MdBlock, MdLink, MdSpan, MdTableAlign, MdTableCell, MdTableRow,
    ScopeRollup, StackPill, UiItemRef, UiKind, UiNode, UiTree,
};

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

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveAudioView {
    pub audio_id: String,
    pub playing: bool,
    pub progress: f32,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub speed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocScope {
    Reader,
    ComposerPreview,
    Inspector,
    WeaveFeed,
}

impl DocScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::ComposerPreview => "preview",
            Self::Inspector => "inspector",
            Self::WeaveFeed => "weave",
        }
    }

    pub fn scrollable_id(self) -> scrollable::Id {
        match self {
            Self::Reader => scrollable::Id::new("subverse-doc-reader-scroll"),
            Self::ComposerPreview => scrollable::Id::new("subverse-doc-preview-scroll"),
            Self::Inspector => scrollable::Id::new("subverse-inspector-scroll"),
            Self::WeaveFeed => scrollable::Id::new("subverse-weave-feed-scroll"),
        }
    }
}

pub fn md_anchor_container_id(scope: DocScope, doc_id: &str, block_idx: u32) -> container::Id {
    container::Id::new(format!(
        "md-anchor:{}:{doc_id}:{block_idx}",
        scope.as_str()
    ))
}

pub struct UiRenderCtx<'a> {
    pub node: &'a subverse_core::SubverseNode,
    pub mode_overrides: &'a HashMap<u32, CollectionMode>,
    pub map_states: &'a HashMap<String, crate::map_widget::DesktopMapViewState>,
    pub active_audio: Option<ActiveAudioView>,
    pub audio_speed: f32,
    pub doc_scope: DocScope,
    pub expand_documents_inline: bool,
    pub in_stack_inspector: bool,
    pub hide_root_collection_bar: bool,
    pub response_draft: Option<&'a crate::ResponseDraftState>,
    pub stack_tos: Option<&'a StackPill>,
    pub suppress_inline_respond_for: Option<String>,
    pub dark: bool,
}

#[derive(Debug, Clone)]
pub enum UiAction {
    TapHandle(String),
    RunWeaveHandle(String),
    OpenRunningWeave(String),
    OpenExternalHandle(String),
    PresentNativePimHandle(String),
    OpenFileFromStack(String),
    SaveFileFromStack(String),
    DrillDown {
        kcats_expr: Option<String>,
        item_handle: Option<String>,
    },
    LoadSnippet(String),
    PayInvoice(String),
    SetCollectionMode {
        node_id: u32,
        mode: CollectionMode,
    },
    OpenImage {
        title: String,
        bytes: Vec<u8>,
    },
    OpenIntroAcceptModal {
        invite_id: String,
        introducer_name: String,
        subject_address: String,
        subject_display_name: String,
        note: Option<String>,
    },
    IgnoreIntro(String),
    OpenWeave(String),
    OpenDocumentReader {
        item_handle: Option<String>,
        doc_id: String,
    },
    OpenCitation {
        target_id: String,
        item_handle: Option<String>,
    },
    OpenRelationsModal {
        target_id: String,
        target_title: String,
    },
    StartRespond {
        item_handle: String,
        summary: String,
    },
    RespondDraftChanged(String),
    RespondSelectTarget(usize),
    RespondSubmitText,
    RespondSubmitStackTos,
    RespondCancel,
    ToggleAudioPlay {
        audio_id: String,
        item_handle: Option<String>,
        duration_ms: u64,
    },
    SeekAudio {
        audio_id: String,
        item_handle: Option<String>,
        duration_ms: u64,
        fraction: f32,
    },
    CycleAudioSpeed,
    JumpToDocAnchor {
        scope: DocScope,
        doc_id: String,
        anchor: String,
        target_block_idx: Option<u32>,
    },
    CopyExternalUrl(String),
    CopyCodeBlock(String),
    IdBadge(IdBadgeAction),
    OpenIdentityProfile(String),
    InspectIdentityResolution {
        signer_id: String,
    },
    FocusScope {
        target_id: String,
    },
    Map(crate::map_widget::MapUiAction),
}

pub fn render_ui_tree<'a>(tree: &'a UiTree, ctx: &UiRenderCtx<'a>) -> Element<'a, UiAction> {
    let root_idx = tree.root as usize;
    if let Some(root_node) = tree.nodes.get(root_idx) {
        render_ui_node_ext(tree, root_node, ctx, false, true, false)
    } else {
        text("Empty value").size(13).into()
    }
}

fn render_ui_node<'a>(
    tree: &'a UiTree,
    node: &'a UiNode,
    ctx: &UiRenderCtx<'a>,
    in_grid: bool,
    show_actions: bool,
) -> Element<'a, UiAction> {
    render_ui_node_ext(tree, node, ctx, in_grid, show_actions, !show_actions)
}

fn render_ui_node_ext<'a>(
    tree: &'a UiTree,
    node: &'a UiNode,
    ctx: &UiRenderCtx<'a>,
    in_grid: bool,
    show_actions: bool,
    is_embedded: bool,
) -> Element<'a, UiAction> {
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);
    let highlighted = node.on_stack || node.sealed_in_tos_stream;

    match &node.kind {
        UiKind::Text { value, monospace } => {
            let mut t = selectable_text(value.as_str()).size(14).color(p.text_primary);
            if *monospace {
                t = t.font(Font::MONOSPACE);
            }
            t.into()
        }

        UiKind::Markdown {
            blocks,
            raw_markdown,
        } => {
            if blocks.is_empty() {
                selectable_text(raw_markdown.as_str())
                    .size(14)
                    .color(p.text_primary)
                    .into()
            } else {
                render_md_blocks(tree, "", blocks, &[], ctx)
            }
        }

        UiKind::Number { value } => selectable_text(value.as_str())
            .size(14)
            .font(Font::MONOSPACE)
            .color(p.accent)
            .into(),

        UiKind::Bool { value } => row![
            text(if *value { "✅" } else { "🔳" })
                .size(14)
                .font(EMOJI_FONT),
            selectable_text(if *value { "true" } else { "false" })
                .size(13)
                .font(Font::MONOSPACE)
                .color(if *value { p.ok } else { p.text_muted }),
        ]
        .spacing(5)
        .align_y(Alignment::Center)
        .into(),

        UiKind::Money { amount_display, .. } => selectable_text(amount_display.as_str())
            .size(15)
            .font(Font::MONOSPACE)
            .color(p.ok)
            .into(),

        UiKind::Timestamp { display, .. } => selectable_text(display.as_str())
            .size(12)
            .color(p.text_muted)
            .into(),

        UiKind::Map {
            map_id,
            title,
            initial_center_lat,
            initial_center_lon,
            initial_zoom,
            tile_publisher,
            tile_root_stream_id,
            markers,
            tracks,
        } => crate::map_widget::render_map_card(
            tree,
            node,
            map_id,
            title,
            *initial_center_lat,
            *initial_center_lon,
            *initial_zoom,
            tile_publisher,
            tile_root_stream_id,
            markers,
            tracks,
            ctx,
            show_actions,
            is_embedded,
        ),

        UiKind::ProgressBar {
            label,
            value,
            detail,
            tone,
        } => {
            let frac = (*value as f32).clamp(0.0, 1.0);
            let bar_color = match tone.as_str() {
                "ok" => p.ok,
                "warn" => p.warn,
                "error" => p.danger,
                _ => p.accent,
            };
            let bg_color = p.bg_elevated;
            let border_color = p.border_subtle;
            column![
                row![
                    selectable_text(label.as_str()).size(12).color(p.text_primary),
                    horizontal_space(),
                    selectable_text(detail.as_str())
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .width(Length::Fill),
                iced::widget::progress_bar(0.0..=1.0, frac)
                    .height(10)
                    .width(Length::Fill)
                    .style(move |_t: &iced::Theme| iced::widget::progress_bar::Style {
                        background: iced::Background::Color(bg_color),
                        bar: iced::Background::Color(bar_color),
                        border: iced::Border {
                            radius: 5.0.into(),
                            width: 1.0,
                            color: border_color,
                        },
                    }),
            ]
            .spacing(4)
            .width(Length::Fill)
            .into()
        }

        UiKind::Location { address, .. } => {
            let mut r = row![
                text("📍").size(16).font(EMOJI_FONT),
                selectable_text(address.as_str())
                    .size(13)
                    .color(p.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(ref h) = node.item_handle {
                r = r.push(horizontal_space());
                r = r.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            container(r)
                .padding([8, 12])
                .width(Length::Fill)
                .style(card_box(dark, false, 10.0))
                .into()
        }

        UiKind::Audio {
            audio_id,
            stream_id: _,
            title,
            duration_ms,
            waveform,
            size_bytes,
            author,
            reshare_allowed,
            blob_ready,
        } => {
            let active = ctx
                .active_audio
                .as_ref()
                .filter(|a| &a.audio_id == audio_id);
            let is_playing = active.is_some_and(|a| a.playing);
            let progress = active.map(|a| a.progress.clamp(0.0, 1.0)).unwrap_or(0.0);
            let pos_ms = active.map(|a| a.position_ms).unwrap_or(0);
            let eff_dur_ms = if *duration_ms > 0 {
                *duration_ms
            } else {
                active.map(|a| a.duration_ms).unwrap_or(0)
            };
            let speed = active.map(|a| a.speed).unwrap_or(ctx.audio_speed);

            let mut card_col = column![].spacing(8).width(Length::Fill);
            if show_actions {
                if let Some(ref parent) = node.responds_to {
                    card_col = card_col.push(responds_to_chip(parent, dark));
                }
            }

            let play_glyph = if is_playing { "⏸" } else { "▶" };
            let can_attempt_play = *blob_ready || *reshare_allowed;
            let play_btn: Element<'a, UiAction> = if can_attempt_play {
                with_tooltip(
                    button(
                        text(play_glyph)
                            .size(14)
                            .font(EMOJI_FONT),
                    )
                    .padding([6, 11])
                    .style(subtle_button(dark, is_playing, 8.0))
                    .on_press(UiAction::ToggleAudioPlay {
                        audio_id: audio_id.clone(),
                        item_handle: node.item_handle.clone(),
                        duration_ms: eff_dur_ms,
                    }),
                    if is_playing {
                        "Pause voice note"
                    } else if *blob_ready {
                        "Play voice note"
                    } else {
                        "Sync & play voice note"
                    },
                    dark,
                )
            } else {
                container(text("🔒").size(14).font(EMOJI_FONT))
                    .padding([6, 10])
                    .style(chip_box(dark, 8.0))
                    .into()
            };

            let wave_canvas = Canvas::new(WaveformCanvas {
                audio_id: audio_id.clone(),
                item_handle: node.item_handle.clone(),
                duration_ms: eff_dur_ms,
                waveform: waveform.clone(),
                progress,
                dark,
            })
            .width(Length::Fill)
            .height(Length::Fixed(34.0));

            let mut controls_row = row![play_btn, wave_canvas]
                .spacing(10)
                .align_y(Alignment::Center);

            if can_attempt_play || active.is_some() {
                controls_row = controls_row.push(with_tooltip(
                    button(
                        text(format_speed(speed))
                            .size(11)
                            .font(Font::MONOSPACE),
                    )
                    .padding([4, 8])
                    .style(subtle_button(dark, (speed - 1.0).abs() > 0.05, 6.0))
                    .on_press(UiAction::CycleAudioSpeed),
                    "Cycle playback speed (1× / 1.5× / 2×)",
                    dark,
                ));
            }
            card_col = card_col.push(controls_row);

            let mut meta_parts: Vec<String> = Vec::new();
            if eff_dur_ms > 0 || pos_ms > 0 {
                meta_parts.push(format!(
                    "{} / {}",
                    format_duration_ms(pos_ms, false),
                    format_duration_ms(eff_dur_ms, true)
                ));
            }
            if let Some(a) = author {
                if !a.is_empty() {
                    meta_parts.push(a.clone());
                }
            }
            if let Some(sz) = size_bytes {
                meta_parts.push(format_bytes(*sz));
            }
            if !blob_ready {
                meta_parts.push(if *reshare_allowed {
                    "⏳ Syncing audio…".to_string()
                } else {
                    "🔒 Eyes-only (key withheld)".to_string()
                });
            } else if !reshare_allowed {
                meta_parts.push("🔒 Eyes-only".to_string());
            }

            let mut info_row = row![
                text("🎙️").size(15).font(EMOJI_FONT),
                column![
                    selectable_text(title.as_str()).size(13).color(p.text_primary),
                    selectable_text(meta_parts.join(" · "))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                ]
                .spacing(1),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some(ref h) = node.item_handle {
                info_row = info_row.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            card_col = card_col.push(info_row);

            if show_actions {
                if !ctx.in_stack_inspector {
                    if let Some(ref sr) = node.scope_rollup {
                        card_col = card_col.push(scope_rollup_banner(sr, dark));
                    }
                }
                if let Some(rel_bar) = relations_footer_row(
                    node.item_handle.as_ref(),
                    node.item_id.as_ref(),
                    node.response_count,
                    node.cited_by_count,
                    title.clone(),
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    true,
                    ctx,
                ) {
                    card_col = card_col.push(rel_bar);
                }
            }

            container(card_col)
                .padding(10)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 10.0))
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
            let mut r = row![
                text("🎬").size(16).font(EMOJI_FONT),
                selectable_text(format!("{title}{dur}"))
                    .size(13)
                    .color(p.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(ref h) = node.item_handle {
                r = r.push(horizontal_space());
                r = r.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            container(r)
                .padding([8, 12])
                .width(Length::Fill)
                .style(card_box(dark, false, 10.0))
                .into()
        }

        UiKind::FileAttachment {
            file_id: _,
            filename,
            mime_type,
            extension,
            byte_size,
            sha256_short,
            author,
            reshare_allowed,
            blob_ready,
            has_key,
            open_blocked,
        } => {
            let mut card_col = column![].spacing(8).width(Length::Fill);
            if show_actions {
                if let Some(ref parent) = node.responds_to {
                    card_col = card_col.push(responds_to_chip(parent, dark));
                }
            }

            let glyph = file_category_glyph(extension, mime_type);
            let mut top_row = row![
                text(glyph).size(18).font(EMOJI_FONT),
                column![
                    row![
                        selectable_text(filename.as_str())
                            .size(14)
                            .color(p.text_primary),
                        container(
                            selectable_text(mime_type.as_str())
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(p.accent),
                        )
                        .padding([2, 6])
                        .style(chip_box(dark, 5.0)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .wrap(),
                    {
                        let mut meta = vec![format_bytes(*byte_size)];
                        if !sha256_short.is_empty() {
                            meta.push(format!("sha:{sha256_short}"));
                        }
                        if let Some(a) = author {
                            if !a.is_empty() {
                                meta.push(a.clone());
                            }
                        }
                        if *blob_ready {
                            meta.push("✓ Local".to_string());
                        } else if !has_key {
                            meta.push("🔒 Key required".to_string());
                        } else {
                            meta.push("☁ Sync on open".to_string());
                        }
                        if !reshare_allowed {
                            meta.push("🔒 Eyes-only".to_string());
                        }
                        selectable_text(meta.join(" · "))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted)
                    }
                ]
                .spacing(3),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some(ref h) = node.item_handle {
                top_row = top_row.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            card_col = card_col.push(top_row);

            if show_actions {
                if ctx.in_stack_inspector {
                    if let Some(ref h) = node.item_handle {
                        let mut action_row = row![].spacing(8).align_y(Alignment::Center);
                        if *open_blocked {
                            action_row = action_row.push(with_tooltip(
                                container(
                                    text("⚠ Save only")
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.danger),
                                )
                                .padding([4, 9])
                                .style(chip_box(dark, 6.0)),
                                "Direct launch blocked for executable/script files — use Save Copy instead",
                                dark,
                            ));
                        } else {
                            let mut open_btn = button(
                                row![
                                    text("📂").size(12).font(EMOJI_FONT),
                                    text("Open").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([4, 10])
                            .style(primary_button(dark, 6.0));
                            if *has_key {
                                open_btn = open_btn.on_press(UiAction::OpenFileFromStack(h.clone()));
                            }
                            action_row = action_row.push(with_tooltip(
                                open_btn,
                                if *has_key {
                                    "Sync/decrypt read-only copy & open with system application"
                                } else {
                                    "Decryption key required"
                                },
                                dark,
                            ));
                        }

                        let mut save_btn = button(
                            row![
                                text("💾").size(12).font(EMOJI_FONT),
                                text("Save Copy").size(11),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 10])
                        .style(subtle_button(dark, false, 6.0));
                        if *has_key {
                            save_btn = save_btn.on_press(UiAction::SaveFileFromStack(h.clone()));
                        }
                        action_row = action_row.push(with_tooltip(
                            save_btn,
                            if *has_key {
                                "Export editable copy to disk"
                            } else {
                                "Decryption key required"
                            },
                            dark,
                        ));
                        card_col = card_col.push(action_row);
                    }
                } else {
                    card_col = card_col.push(
                        text("Push to Stack to open or save")
                            .size(11)
                            .color(p.text_muted),
                    );
                }

                if !ctx.in_stack_inspector {
                    if let Some(ref sr) = node.scope_rollup {
                        card_col = card_col.push(scope_rollup_banner(sr, dark));
                    }
                }
                if let Some(rel_bar) = relations_footer_row(
                    node.item_handle.as_ref(),
                    node.item_id.as_ref(),
                    node.response_count,
                    node.cited_by_count,
                    filename.clone(),
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    true,
                    ctx,
                ) {
                    card_col = card_col.push(rel_bar);
                }
            }

            container(card_col)
                .padding(10)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 10.0))
                .into()
        }

        UiKind::Document {
            doc_id,
            stream_id: _,
            title,
            summary,
            author_id,
            author_name,
            published_at_ms: _,
            published_at_display,
            reading_time_mins,
            hero_media_node,
            blocks,
            anchors,
            raw_markdown: _,
            body_loaded,
        } => {
            let mut card_col = column![].spacing(8).width(Length::Fill);
            if show_actions {
                if let Some(ref parent) = node.responds_to {
                    card_col = card_col.push(responds_to_chip(parent, dark));
                }
            }

            let show_author_in_card = show_actions || ctx.expand_documents_inline;
            let has_author_profile =
                show_author_in_card && !author_id.is_empty() && author_id != "anon";
            let mut meta_parts = Vec::new();
            if show_author_in_card && !has_author_profile && !author_name.is_empty() {
                meta_parts.push(author_name.clone());
            }
            if !published_at_display.is_empty() {
                meta_parts.push(published_at_display.clone());
            }
            if show_actions || ctx.expand_documents_inline || *reading_time_mins > 1 {
                meta_parts.push(format!("{} min read", (*reading_time_mins).max(1)));
            }
            let meta_line = meta_parts.join(" · ");

            let title_size = if ctx.expand_documents_inline { 19 } else { 16 };
            let mut top_bar = row![
                selectable_text(title.as_str())
                    .size(title_size)
                    .font(Font {
                        weight: FontWeight::Bold,
                        ..Font::DEFAULT
                    })
                    .color(p.text_primary),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if !ctx.expand_documents_inline {
                top_bar = top_bar.push(
                    button(text("📖 Read").size(11))
                        .padding([3, 9])
                        .style(subtle_button(dark, true, 6.0))
                        .on_press(UiAction::OpenDocumentReader {
                            item_handle: node.item_handle.clone(),
                            doc_id: doc_id.clone(),
                        }),
                );
            }

            if let Some(ref h) = node.item_handle {
                top_bar = top_bar.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            card_col = card_col.push(top_bar);

            if has_author_profile || !meta_line.is_empty() {
                let mut meta_row = row![].spacing(6).align_y(Alignment::Center);
                if has_author_profile {
                    let lbl = format!(
                        "{} Root ID",
                        if author_name.is_empty() {
                            "Author"
                        } else {
                            author_name.as_str()
                        }
                    );
                    meta_row = meta_row.push(visual_hash_badge(
                        author_id,
                        &lbl,
                        18.0,
                        dark,
                        UiAction::IdBadge,
                    ));
                    let author_label = if author_name.trim().is_empty() {
                        "No public name"
                    } else {
                        author_name.as_str()
                    };
                    meta_row = meta_row.push(
                        button(text(author_label).size(11).color(p.accent))
                            .padding([1, 5])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(UiAction::OpenIdentityProfile(author_id.clone())),
                    );
                }
                if !meta_line.is_empty() {
                    meta_row = meta_row.push(selectable_text(meta_line).size(11).color(p.text_muted));
                }
                card_col = card_col.push(meta_row);
            }

            if !ctx.expand_documents_inline {
                let mut preview_row = row![].spacing(10).align_y(Alignment::Center);
                if let Some(hero_idx) = hero_media_node {
                    if let Some(hero_node) = tree.nodes.get(*hero_idx as usize) {
                        if let UiKind::Image {
                            preview_bytes: Some(ref bytes),
                            ref alt,
                            ..
                        } = hero_node.kind
                        {
                            if let Some(thumb) = clickable_thumbnail(
                                bytes,
                                if alt.is_empty() { title.clone() } else { alt.clone() },
                                68.0,
                                dark,
                            ) {
                                preview_row = preview_row.push(thumb);
                            }
                        }
                    }
                }
                if !summary.is_empty() {
                    preview_row = preview_row.push(
                        selectable_text(summary.as_str())
                            .size(13)
                            .color(p.text_muted)
                            .width(Length::Fill),
                    );
                }
                if hero_media_node.is_some() || !summary.is_empty() {
                    card_col = card_col.push(preview_row);
                }
            } else {
                card_col = card_col.push(horizontal_rule(1));
                if !*body_loaded && blocks.is_empty() {
                    card_col = card_col.push(
                        container(
                            row![
                                text("⏳").size(14).font(EMOJI_FONT),
                                text("Syncing document sub-stream…")
                                    .size(12)
                                    .color(p.text_muted),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(chip_box(dark, 8.0)),
                    );
                } else {
                    card_col = card_col.push(render_md_blocks(tree, doc_id, blocks, anchors, ctx));
                }
            }

            if show_actions {
                if !ctx.in_stack_inspector {
                    if let Some(ref sr) = node.scope_rollup {
                        card_col = card_col.push(scope_rollup_banner(sr, dark));
                    }
                }
                if let Some(rel_bar) = relations_footer_row(
                    node.item_handle.as_ref(),
                    node.item_id.as_ref(),
                    node.response_count,
                    node.cited_by_count,
                    title.clone(),
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    true,
                    ctx,
                ) {
                    card_col = card_col.push(rel_bar);
                }
            }

            container(card_col)
                .padding(12)
                .width(Length::Fill)
                .style(card_box(dark, highlighted, 12.0))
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
            if show_actions {
                if let Some(ref parent) = node.responds_to {
                    body = body.push(responds_to_chip(parent, dark));
                }
            }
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
                            selectable_text(status_msg).size(12).color(p.text_muted),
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

            let mut info_col =
                column![selectable_text(alt.as_str()).size(14).color(p.text_primary)].spacing(2);
            if !meta_parts.is_empty() {
                info_col = info_col
                    .push(selectable_text(meta_parts.join(" · ")).size(12).color(p.text_muted));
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
            if show_actions {
                if !ctx.in_stack_inspector {
                    if let Some(ref sr) = node.scope_rollup {
                        body = body.push(scope_rollup_banner(sr, dark));
                    }
                }
                if let Some(rel_bar) = relations_footer_row(
                    node.item_handle.as_ref(),
                    node.item_id.as_ref(),
                    node.response_count,
                    node.cited_by_count,
                    alt.clone(),
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    true,
                    ctx,
                ) {
                    body = body.push(rel_bar);
                }
            }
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
                    selectable_text(code.as_str())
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
            author_id,
            author_name,
            is_own,
            sent_at_ms: _,
            sent_at_display,
            content_node,
            signer_id,
            signer_label,
        } => {
            let inner_node_opt = tree.nodes.get(*content_node as usize);
            let inner = inner_node_opt
                .map(|n| render_ui_node_ext(tree, n, ctx, false, false, false))
                .unwrap_or_else(|| text("").into());

            let parent_ref = node
                .responds_to
                .as_ref()
                .or_else(|| inner_node_opt.and_then(|n| n.responds_to.as_ref()));
            let resp_cnt = node
                .response_count
                .max(inner_node_opt.map(|n| n.response_count).unwrap_or(0));
            let cite_cnt = node
                .cited_by_count
                .max(inner_node_opt.map(|n| n.cited_by_count).unwrap_or(0));
            let eff_handle = node
                .item_handle
                .as_ref()
                .or_else(|| inner_node_opt.and_then(|n| n.item_handle.as_ref()));
            let eff_id = node
                .item_id
                .as_ref()
                .or_else(|| inner_node_opt.and_then(|n| n.item_id.as_ref()));
            let summary_hint = inner_node_opt
                .map(|n| node_summary_hint(tree, n))
                .unwrap_or_else(|| "Message".to_string());

            let mut bubble_col = column![].spacing(6);
            if show_actions {
                if let Some(parent) = parent_ref {
                    bubble_col = bubble_col.push(responds_to_chip(parent, dark));
                }
            }
            bubble_col = bubble_col.push(inner);
            if show_actions && !ctx.in_stack_inspector {
                if let Some(ref sr) = node.scope_rollup {
                    bubble_col = bubble_col.push(scope_rollup_banner(sr, dark));
                }
            }

            let bubble = container(bubble_col)
                .padding([8, 12])
                .width(Length::Shrink)
                .max_width(860.0)
                .style(message_bubble_box(dark, *is_own));

            let rel_footer = if show_actions {
                relations_footer_row(
                    eff_handle,
                    eff_id,
                    resp_cnt,
                    cite_cnt,
                    summary_hint,
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    false,
                    ctx,
                )
            } else {
                None
            };
            let inline_reply_el = if show_actions {
                eff_handle.and_then(|h| inline_respond_box(h, ctx))
            } else {
                None
            };

            let via_chip_opt: Option<Element<'a, UiAction>> = signer_id.as_ref().map(|sig| {
                let via_lbl = signer_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| &sig[..sig.len().min(10)]);
                with_tooltip(
                    button(
                        text(format!("🔗 via {via_lbl}"))
                            .size(10)
                            .color(p.accent),
                    )
                    .padding([2, 6])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::InspectIdentityResolution {
                        signer_id: sig.clone(),
                    }),
                    "Click to inspect merged identity & verified same_actor_as proof".to_string(),
                    dark,
                )
            });

            if *is_own {
                let mut msg_col = column![bubble].spacing(3).align_x(Alignment::End);
                if via_chip_opt.is_some()
                    || !sent_at_display.is_empty()
                    || rel_footer.is_some()
                {
                    let mut bottom_row = row![].spacing(8).align_y(Alignment::Center);
                    if let Some(rf) = rel_footer {
                        bottom_row = bottom_row.push(rf);
                    }
                    if let Some(vc) = via_chip_opt {
                        bottom_row = bottom_row.push(vc);
                    }
                    if !sent_at_display.is_empty() {
                        bottom_row = bottom_row.push(
                            selectable_text(sent_at_display.as_str())
                                .size(10)
                                .color(p.text_muted),
                        );
                    }
                    msg_col = msg_col.push(container(bottom_row).padding([0, 4]));
                }
                if let Some(ir) = inline_reply_el {
                    msg_col = msg_col.push(container(ir).max_width(860.0));
                }
                container(msg_col)
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 24.0,
                    })
                    .width(Length::Fill)
                    .align_x(Alignment::End)
                    .into()
            } else {
                let has_author_badge = !author_id.is_empty() && author_id != "anon";
                let mut msg_col = column![].spacing(3).align_x(Alignment::Start);
                if has_author_badge
                    || !author_name.is_empty()
                    || via_chip_opt.is_some()
                    || !sent_at_display.is_empty()
                {
                    let mut meta_row = row![].spacing(6).align_y(Alignment::Center);
                    if has_author_badge {
                        let lbl = format!(
                            "{} Root ID",
                            if author_name.is_empty() {
                                "Author"
                            } else {
                                author_name.as_str()
                            }
                        );
                        meta_row = meta_row.push(visual_hash_badge(
                            author_id,
                            &lbl,
                            18.0,
                            dark,
                            UiAction::IdBadge,
                        ));
                    }
                    if has_author_badge {
                        let author_label = if author_name.trim().is_empty() {
                            "No public name"
                        } else {
                            author_name.as_str()
                        };
                        meta_row = meta_row.push(
                            button(text(author_label).size(11).color(p.accent))
                                .padding([1, 5])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(UiAction::OpenIdentityProfile(author_id.clone())),
                        );
                    } else if !author_name.is_empty() {
                        meta_row = meta_row
                            .push(selectable_text(author_name.as_str()).size(11).color(p.accent));
                    }
                    if let Some(vc) = via_chip_opt {
                        meta_row = meta_row.push(vc);
                    }
                    if !sent_at_display.is_empty() {
                        meta_row = meta_row.push(
                            selectable_text(sent_at_display.as_str())
                                .size(10)
                                .color(p.text_muted),
                        );
                    }
                    msg_col = msg_col.push(container(meta_row).padding([0, 4]));
                }
                msg_col = msg_col.push(bubble);
                if let Some(rf) = rel_footer {
                    msg_col = msg_col.push(container(rf).padding([0, 4]));
                }
                if let Some(ir) = inline_reply_el {
                    msg_col = msg_col.push(container(ir).max_width(860.0));
                }
                container(msg_col)
                    .padding(Padding {
                        top: 0.0,
                        right: 24.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill)
                    .align_x(Alignment::Start)
                    .into()
            }
        }

        UiKind::PipeView {
            label,
            direction,
            hint,
        } => {
            if let Some(ref handle) = node.item_handle {
                let header = row![
                    text(format!("⇄ Pipe ({direction}) · {label}"))
                        .size(14)
                        .color(p.accent),
                    text("↗").size(12).color(p.accent),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                let body = column![
                    header,
                    text(hint.as_str()).size(12).color(p.text_muted),
                ]
                .spacing(4);
                let btn = button(body)
                    .padding(10)
                    .width(Length::Fill)
                    .style(subtle_button(dark, true, 10.0))
                    .on_press(UiAction::TapHandle(handle.clone()));
                with_tooltip(btn, "Push pipe onto stack".to_string(), dark)
            } else {
                let body = column![
                    selectable_text(format!("⇄ Pipe ({direction}) · {label}"))
                        .size(14)
                        .color(p.accent),
                    selectable_text(hint.as_str()).size(12).color(p.text_muted),
                ]
                .spacing(4);
                container(body)
                    .padding(10)
                    .width(Length::Fill)
                    .style(card_box(dark, true, 10.0))
                    .into()
            }
        }

        UiKind::StreamView {
            stream_id,
            title,
            total_bytes,
            substreams,
            truncated_count,
        } => {
            let total_items = substreams.len() as u32 + *truncated_count;
            let mut header = row![
                selectable_text(format!("🌊 {title}"))
                    .size(14)
                    .color(p.text_primary),
                horizontal_space(),
                selectable_text(format!(
                    "Append-only · {} items · {}",
                    total_items,
                    format_bytes(*total_bytes)
                ))
                .size(12)
                .color(p.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if !stream_id.is_empty() {
                header = header.push(copy_id_chip(
                    stream_id,
                    "Stream ID",
                    "📋 ID",
                    dark,
                    UiAction::IdBadge,
                ));
            }

            if let Some(ref h) = node.item_handle {
                header = header.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }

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
                        selectable_text(sub.title.as_str())
                            .size(13)
                            .color(p.text_primary),
                        selectable_text(meta).size(11).color(p.text_muted),
                    ]
                    .spacing(1),
                );
                item_row = item_row.push(horizontal_space());
                if !sub.include_key {
                    item_row = item_row.push(
                        selectable_text("🔒 Key withheld")
                            .size(11)
                            .color(p.warn),
                    );
                }
                col = col.push(
                    container(item_row)
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(chip_box(dark, 8.0)),
                );
            }
            if *truncated_count > 0 {
                col = col.push(
                    selectable_text(format!("… +{truncated_count} more items"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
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
            let mut header_row = row![
                selectable_text("⚡ Lightning Invoice")
                    .size(14)
                    .color(p.text_primary),
                horizontal_space(),
                selectable_text(status_txt)
                    .size(12)
                    .color(if *paid { p.ok } else { p.warn }),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(ref h) = node.item_handle {
                header_row = header_row.push(plus_stack_button(
                    h,
                    node.on_stack,
                    node.sealed_in_tos_stream,
                    dark,
                ));
            }
            let mut col = column![
                header_row,
                row![
                    selectable_text("Total").size(13).color(p.text_muted),
                    horizontal_space(),
                    selectable_text(format!("{fiat_display} ({sats} sats)"))
                        .size(14)
                        .font(Font::MONOSPACE)
                        .color(p.text_primary),
                ],
            ]
            .spacing(6);

            if !memo.is_empty() {
                col = col.push(selectable_text(memo.as_str()).size(12).color(p.text_muted));
            }
            if let Some(addr) = shipping_address {
                if !addr.is_empty() {
                    col = col.push(
                        selectable_text(format!("Ship to: {addr}"))
                            .size(12)
                            .color(p.text_muted),
                    );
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
            note,
            is_own,
            subject_weave_id,
            status,
            ..
        } => {
            let is_pending = status == "pending" && !*is_own;
            let headline = if *is_own {
                format!("🔗 You introduced this contact to {subject_display_name}")
            } else {
                match status.as_str() {
                    "auto_accepted" => {
                        format!("⚡ {introducer_name} introduced you to {subject_display_name}")
                    }
                    "already_contact" => {
                        format!("🔗 {introducer_name} introduced you to {subject_display_name}")
                    }
                    _ => {
                        format!("🔗 {introducer_name} wants to introduce you to {subject_display_name}")
                    }
                }
            };
            let status_badge = match status.as_str() {
                "sent" => ("Sent", p.text_muted),
                "accepted" => ("✓ Accepted", p.ok),
                "auto_accepted" => ("⚡ Auto-added", p.ok),
                "already_contact" => ("Already a Contact", p.text_muted),
                "ignored" => ("Ignored", p.text_muted),
                _ => ("Pending", p.accent),
            };
            let mut col = column![
                row![
                    visual_hash_badge(
                        subject_address,
                        "Subject Root ID",
                        34.0,
                        dark,
                        UiAction::IdBadge
                    ),
                    selectable_text(headline).size(14).color(p.text_primary),
                    horizontal_space(),
                    selectable_text(status_badge.0).size(12).color(status_badge.1),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(6);

            if let Some(ref note_str) = note {
                if !note_str.trim().is_empty() {
                    col = col.push(
                        container(
                            selectable_text(format!("\"{note_str}\""))
                                .size(12)
                                .color(p.text_muted),
                        )
                        .padding([5, 9])
                        .width(Length::Fill)
                        .style(chip_box(dark, 6.0)),
                    );
                }
            }

            if is_pending {
                col = col.push(
                    row![
                        button(text("Add Contact…").size(12))
                            .padding([5, 12])
                            .style(primary_button(dark, 7.0))
                            .on_press(UiAction::OpenIntroAcceptModal {
                                invite_id: invite_id.clone(),
                                introducer_name: introducer_name.clone(),
                                subject_address: subject_address.clone(),
                                subject_display_name: subject_display_name.clone(),
                                note: note.clone(),
                            }),
                        button(text("Ignore").size(12))
                            .padding([5, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(UiAction::IgnoreIntro(invite_id.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            } else if matches!(
                status.as_str(),
                "accepted" | "auto_accepted" | "already_contact" | "sent"
            ) {
                if let Some(ref wid) = subject_weave_id {
                    col = col.push(
                        row![
                            horizontal_space(),
                            button(text("Open Weave →").size(12))
                                .padding([5, 12])
                                .style(subtle_button(dark, false, 7.0))
                                .on_press(UiAction::OpenWeave(wid.clone())),
                        ]
                        .align_y(Alignment::Center),
                    );
                }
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
            let is_headerless = title.is_none() && type_label.is_none();
            let has_left_header =
                !is_headerless || media_node.is_some() || description.as_deref().is_some_and(|d| !d.is_empty());
            let has_right_header =
                metric_node.is_some() || (show_actions && node.item_handle.is_some());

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

            let heading_opt = title.as_deref().or(type_label.as_deref());
            if heading_opt.is_some() || description.as_deref().is_some_and(|d| !d.is_empty()) {
                let mut title_col = column![].spacing(2);
                if let Some(h_txt) = heading_opt {
                    let mut heading_row =
                        row![selectable_text(h_txt).size(14).color(p.text_primary)]
                            .spacing(8)
                            .align_y(Alignment::Center);
                    if ctx.in_stack_inspector {
                        if let (Some(_), Some(t_lbl)) = (title.as_deref(), type_label.as_deref()) {
                            heading_row = heading_row.push(
                                container(
                                    selectable_text(t_lbl)
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                )
                                .padding([2, 6])
                                .style(chip_box(dark, 5.0)),
                            );
                        }
                    }
                    title_col = title_col.push(heading_row);
                }
                if let Some(desc) = description {
                    if !desc.is_empty() {
                        title_col = title_col
                            .push(selectable_text(desc.as_str()).size(12).color(p.text_muted));
                    }
                }
                top_left = top_left.push(title_col);
            }

            let mut top_right = row![].spacing(8).align_y(Alignment::Center);
            if let Some(metric) = metric_or_media_node(*metric_node, tree) {
                top_right = top_right.push(render_ui_node(tree, metric, ctx, false, false));
            }
            if show_actions {
                top_right =
                    push_card_capability_buttons(top_right, node.item_handle.as_ref(), ctx, dark);
                if let Some(ref h) = node.item_handle {
                    top_right = top_right.push(plus_stack_button(
                        h,
                        node.on_stack,
                        node.sealed_in_tos_stream,
                        dark,
                    ));
                }
            }

            let mut card_col = column![].spacing(8).width(Length::Fill);
            if show_actions {
                if let Some(ref parent) = node.responds_to {
                    card_col = card_col.push(responds_to_chip(parent, dark));
                }
            }
            if has_left_header || has_right_header {
                card_col = card_col.push(
                    row![top_left, horizontal_space(), top_right]
                        .spacing(8)
                        .align_y(Alignment::Center),
                );
            }

            if !fields.is_empty() {
                let mut field_rows = column![].spacing(6).width(Length::Fill);
                let mut scalar_chips = Vec::new();
                for f in fields {
                    if let Some(val_node) = tree.nodes.get(f.value_node as usize) {
                        let chip_preview = if is_prose_assoc_field(&f.key, val_node, is_headerless)
                        {
                            None
                        } else {
                            scalar_preview(val_node)
                        };
                        if let Some(preview) = chip_preview {
                            scalar_chips.push((f.key.as_str(), preview));
                        } else if matches!(
                            val_node.kind,
                            UiKind::ProgressBar { .. } | UiKind::Map { .. }
                        ) || should_hide_adhoc_field_label(&f.key, is_headerless)
                        {
                            field_rows =
                                field_rows.push(render_ui_node(tree, val_node, ctx, false, false));
                        } else {
                            field_rows = field_rows.push(
                                column![
                                    selectable_text(format!("{}:", f.key))
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    render_ui_node(tree, val_node, ctx, false, false),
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
                                    selectable_text(format!("{k}:"))
                                        .size(11)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    selectable_text(v.clone())
                                        .size(12)
                                        .color(p.text_primary),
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

            if show_actions {
                if !ctx.in_stack_inspector {
                    if let Some(ref sr) = node.scope_rollup {
                        card_col = card_col.push(scope_rollup_banner(sr, dark));
                    }
                }
                let heading_hint = heading_opt.unwrap_or("Card").to_string();
                if let Some(rel_bar) = relations_footer_row(
                    node.item_handle.as_ref(),
                    node.item_id.as_ref(),
                    node.response_count,
                    node.cited_by_count,
                    heading_hint,
                    !ctx.in_stack_inspector && node.scope_rollup.is_none(),
                    true,
                    ctx,
                ) {
                    card_col = card_col.push(rel_bar);
                }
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
            let mut header_left = row![container(
                selectable_text(type_label)
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(badge_color),
            )
            .padding([2, 8])
            .style(chip_box(dark, 6.0)),]
            .spacing(8)
            .align_y(Alignment::Center);

            if let Some(sub) = subtitle {
                header_left = header_left.push(
                    selectable_text(sub)
                        .size(13)
                        .color(if *is_error { p.danger } else { p.text_primary }),
                );
            }

            let mut header = row![header_left, horizontal_space()]
                .spacing(8)
                .align_y(Alignment::Center);
            header = push_card_capability_buttons(header, node.item_handle.as_ref(), ctx, dark);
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
                let key_text = selectable_text(&r.key)
                    .size(if is_pure_emoji_key { 15 } else { 12 })
                    .font(if is_pure_emoji_key {
                        EMOJI_FONT
                    } else {
                        Font::MONOSPACE
                    })
                    .color(p.text_muted);
                let key_cell = container(key_text).width(Length::Fixed(116.0));

                let val_el = render_ui_node(tree, val_node, ctx, false, false);
                let is_compact_val = matches!(
                    &val_node.kind,
                    UiKind::DrilldownRef { .. }
                        | UiKind::Text { .. }
                        | UiKind::Number { .. }
                        | UiKind::Bool { .. }
                        | UiKind::BytesView { .. }
                ) || matches!(
                    &val_node.kind,
                    UiKind::CollectionView {
                        items,
                        is_set: false,
                        ..
                    } if items.is_empty()
                );
                let val_col: Element<'a, UiAction> = if let Some(ref hint) = r.preview_hint {
                    if is_compact_val {
                        row![
                            val_el,
                            selectable_text(hint)
                                .size(11)
                                .color(p.text_muted)
                                .width(Length::Fill),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .into()
                    } else {
                        column![val_el, selectable_text(hint).size(11).color(p.text_muted)]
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
                    selectable_text(format!("… +{truncated_count} more entries"))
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
            let tip = match drill_kcats {
                Some(expr) => format!("Push onto stack: {expr}"),
                None => "Push onto stack".to_string(),
            };
            if is_empty_list_summary(type_name, summary) {
                let trigger = mouse_area(text("🔳").size(14).font(EMOJI_FONT))
                    .on_press(UiAction::DrillDown {
                        kcats_expr: drill_kcats.clone(),
                        item_handle: node.item_handle.clone(),
                    })
                    .interaction(mouse::Interaction::Pointer);
                return with_tooltip(trigger, tip, dark);
            }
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

            with_tooltip(pill, tip, dark)
        }

        UiKind::BytesView { byte_len, preview } => {
            let mut r = row![
                container(
                    selectable_text(format_bytes(*byte_len))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.accent),
                )
                .padding([2, 7])
                .style(chip_box(dark, 6.0)),
                selectable_text(preview)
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
            let has_inline_prose = !ctx.in_stack_inspector
                && !*is_set
                && *truncated_count == 0
                && !*supports_table
                && *default_mode == CollectionMode::List
                && items.iter().any(|cid| {
                    tree.nodes.get(*cid as usize).is_some_and(|cn| {
                        matches!(cn.kind, UiKind::Text { .. } | UiKind::Markdown { .. })
                    })
                });
            let ignore_overrides =
                (ctx.hide_root_collection_bar && node.id == tree.root) || has_inline_prose;
            let active_mode = if ignore_overrides {
                *default_mode
            } else {
                ctx.mode_overrides
                    .get(&node.id)
                    .copied()
                    .unwrap_or(*default_mode)
            };

            let mut outer = column![].spacing(8).width(Length::Fill);

            if !ignore_overrides && (items.len() >= 2 || *is_set || *truncated_count > 0) {
                let mut mode_bar = row![].spacing(6).align_y(Alignment::Center);
                if items.len() >= 2 {
                    let list_active = active_mode == CollectionMode::List;
                    mode_bar = mode_bar.push(with_tooltip(
                        button(view_mode_icon(CollectionMode::List, list_active, dark))
                            .padding([4, 6])
                            .style(subtle_button(dark, list_active, 6.0))
                            .on_press(UiAction::SetCollectionMode {
                                node_id: node.id,
                                mode: CollectionMode::List,
                            }),
                        "List view",
                        dark,
                    ));
                    let grid_active = active_mode == CollectionMode::Grid;
                    mode_bar = mode_bar.push(with_tooltip(
                        button(view_mode_icon(CollectionMode::Grid, grid_active, dark))
                            .padding([4, 6])
                            .style(subtle_button(dark, grid_active, 6.0))
                            .on_press(UiAction::SetCollectionMode {
                                node_id: node.id,
                                mode: CollectionMode::Grid,
                            }),
                        "Grid view",
                        dark,
                    ));
                    if *supports_table {
                        let table_active = active_mode == CollectionMode::Table;
                        mode_bar = mode_bar.push(with_tooltip(
                            button(view_mode_icon(CollectionMode::Table, table_active, dark))
                                .padding([4, 6])
                                .style(subtle_button(dark, table_active, 6.0))
                                .on_press(UiAction::SetCollectionMode {
                                    node_id: node.id,
                                    mode: CollectionMode::Table,
                                }),
                            "Table view",
                            dark,
                        ));
                    }
                }

                let count_label = if *is_set {
                    format!("Set · {} items", items.len())
                } else {
                    format!("{} items", items.len())
                };
                let mut top = row![
                    selectable_text(count_label)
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
                    outer = outer.push(render_comparison_table(
                        tree,
                        table_columns,
                        items,
                        ctx.in_stack_inspector,
                        dark,
                    ));
                }
                CollectionMode::Grid => {
                    let mut grid_col = column![].spacing(8);
                    for pair in items.chunks(2) {
                        let mut r = row![].spacing(8);
                        for child_id in pair {
                            if let Some(child_node) = tree.nodes.get(*child_id as usize) {
                                r = r.push(
                                    container(render_ui_node(tree, child_node, ctx, true, true))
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
                        let empty_el: Element<'a, UiAction> = if *is_set {
                            selectable_text("Empty set")
                                .size(13)
                                .font(Font::MONOSPACE)
                                .color(p.text_muted)
                                .into()
                        } else {
                            text("🔳").size(14).font(EMOJI_FONT).into()
                        };
                        outer = outer.push(empty_el);
                    } else {
                        let mut list_col = column![].spacing(6);
                        for (idx, child_id) in items.iter().enumerate() {
                            if let Some(child_node) = tree.nodes.get(*child_id as usize) {
                                let child_el = render_ui_node(tree, child_node, ctx, false, true);
                                if *is_set {
                                    list_col = list_col.push(child_el);
                                } else {
                                    list_col = list_col.push(
                                        row![
                                            selectable_text(format!("[{idx}]"))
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
                    selectable_text(format!("… +{truncated_count} more items"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                );
            }

            outer.into()
        }
    }
}

/// Renders structured Markdown blocks (`Document` body and Document Reader content),
/// strictly keeping external `https://` links copy-only, external images blocked,
/// and `#anchor` links scrolling smoothly within the enclosing document container.
pub fn render_md_blocks<'a>(
    tree: &'a UiTree,
    doc_id: &'a str,
    blocks: &'a [MdBlock],
    anchors: &'a [MdAnchor],
    ctx: &UiRenderCtx<'a>,
) -> Element<'a, UiAction> {
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);
    let anchored_indices: HashSet<usize> = anchors.iter().map(|a| a.block_index as usize).collect();
    let mut col = column![].spacing(8).width(Length::Fill);

    for (block_idx, block) in blocks.iter().enumerate() {
        let block_el: Element<'a, UiAction> = match block {
            MdBlock::Heading { level, spans } => {
                let sz = match level {
                    1 => 22.0,
                    2 => 18.5,
                    3 => 16.0,
                    _ => 15.0,
                };
                let heading_txt = render_md_spans(
                    spans,
                    sz,
                    LineHeight::Relative(1.3),
                    true,
                    false,
                    &p,
                    ctx.doc_scope,
                    doc_id,
                    anchors,
                );
                let mut h_col = column![heading_txt].spacing(4).width(Length::Fill);
                if *level <= 2 {
                    h_col = h_col.push(horizontal_rule(1));
                }
                container(h_col)
                    .padding(Padding {
                        top: if block_idx > 0 { 8.0 } else { 0.0 },
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill)
                    .into()
            }
            MdBlock::Paragraph { spans } => render_md_spans(
                spans,
                14.0,
                LineHeight::Relative(1.5),
                false,
                false,
                &p,
                ctx.doc_scope,
                doc_id,
                anchors,
            ),
            MdBlock::Quote { lines } => container(render_md_spans(
                lines,
                13.5,
                LineHeight::Relative(1.5),
                false,
                true,
                &p,
                ctx.doc_scope,
                doc_id,
                anchors,
            ))
            .padding([6, 12])
            .width(Length::Fill)
            .style(chip_box(dark, 6.0))
            .into(),
            MdBlock::ListItem { bullet, spans } => row![
                text(bullet.as_str())
                    .size(13)
                    .font(Font::MONOSPACE)
                    .color(p.accent),
                render_md_spans(
                    spans,
                    14.0,
                    LineHeight::Relative(1.5),
                    false,
                    false,
                    &p,
                    ctx.doc_scope,
                    doc_id,
                    anchors,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Start)
            .width(Length::Fill)
            .into(),
            MdBlock::CodeBlock { lang, code } => {
                let lang_lbl = lang.as_deref().filter(|s| !s.is_empty()).unwrap_or("code");
                let code_header = row![
                    selectable_text(lang_lbl)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    horizontal_space(),
                    button(text("📋 Copy").size(11))
                        .padding([2, 8])
                        .style(subtle_button(dark, false, 5.0))
                        .on_press(UiAction::CopyCodeBlock(code.clone())),
                ]
                .align_y(Alignment::Center);
                container(
                    column![
                        code_header,
                        selectable_text(code.as_str())
                            .size(12.5)
                            .font(Font::MONOSPACE)
                            .color(p.text_primary),
                    ]
                    .spacing(6)
                    .width(Length::Fill),
                )
                .padding(10)
                .width(Length::Fill)
                .style(chip_box(dark, 8.0))
                .into()
            }
            MdBlock::EmbeddedMedia {
                ref_id,
                caption,
                media_node,
            } => {
                let mut embed_col = column![].spacing(4).width(Length::Fill);
                if let Some(m_node) = media_node.and_then(|idx| tree.nodes.get(idx as usize)) {
                    embed_col = embed_col.push(render_ui_node(tree, m_node, ctx, false, false));
                } else {
                    embed_col = embed_col.push(
                        container(
                            row![
                                text("⏳").size(14).font(EMOJI_FONT),
                                selectable_text(format!(
                                    "Syncing embedded media (subverse:{ref_id})…"
                                ))
                                .size(12)
                                .color(p.text_muted),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(chip_box(dark, 8.0)),
                    );
                }
                if !caption.trim().is_empty() {
                    embed_col = embed_col
                        .push(selectable_text(caption.as_str()).size(11).color(p.text_muted));
                }
                embed_col.into()
            }
            MdBlock::ExternalImageBlocked { alt, url } => {
                let desc = if alt.trim().is_empty() {
                    "External image blocked (no remote HTTP fetch)".to_string()
                } else {
                    format!("External image blocked (no remote HTTP fetch): {alt}")
                };
                container(
                    row![
                        text("🛡️").size(14).font(EMOJI_FONT),
                        selectable_text(desc)
                            .size(12)
                            .color(p.warn)
                            .width(Length::Fill),
                        button(text("📋 Copy URL").size(11))
                            .padding([2, 8])
                            .style(subtle_button(dark, false, 5.0))
                            .on_press(UiAction::CopyExternalUrl(url.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(chip_box(dark, 8.0))
                .into()
            }
            MdBlock::Table {
                alignments,
                headers,
                rows,
            } => render_md_table(alignments, headers, rows, &p, ctx.doc_scope, doc_id, anchors),
            MdBlock::Rule => horizontal_rule(1).into(),
        };

        let wrapped = if anchored_indices.contains(&block_idx) {
            container(block_el)
                .id(md_anchor_container_id(
                    ctx.doc_scope,
                    doc_id,
                    block_idx as u32,
                ))
                .width(Length::Fill)
                .into()
        } else {
            block_el
        };
        col = col.push(wrapped);
    }

    col.into()
}

fn md_span_to_iced<'a>(
    s: &'a MdSpan,
    p: &Palette,
    size_px: f32,
    force_bold: bool,
    force_italic: bool,
) -> iced::widget::text::Span<'a, MdLink, Font> {
    let is_bold = s.bold || force_bold;
    let is_italic = s.italic || force_italic;
    let font = if s.monospace {
        Font {
            weight: if is_bold {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            },
            style: if is_italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..Font::MONOSPACE
        }
    } else if is_bold || is_italic {
        Font {
            weight: if is_bold {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            },
            style: if is_italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..Font::DEFAULT
        }
    } else {
        Font::DEFAULT
    };

    let (display_text, color, underline) = match &s.link {
        Some(MdLink::SubverseCitation { .. }) | Some(MdLink::InternalAnchor { .. }) => {
            (Cow::Borrowed(s.text.as_str()), Some(p.accent), true)
        }
        Some(MdLink::ExternalCopyOnly { .. }) => {
            (Cow::Owned(format!("{} 📋", s.text)), Some(p.warn), true)
        }
        None => (
            Cow::Borrowed(s.text.as_str()),
            if s.monospace { Some(p.accent) } else { None },
            false,
        ),
    };

    let mut sp = span::<MdLink, Font>(display_text).font(font).size(size_px);
    if let Some(c) = color {
        sp = sp.color(c);
    }
    if underline {
        sp = sp.underline(true);
    }
    if s.strikethrough {
        sp = sp.strikethrough(true);
    }
    if s.monospace {
        sp = sp.background(p.bg_chip).padding([1, 4]);
    }
    if let Some(ref lnk) = s.link {
        sp = sp.link(lnk.clone());
    }
    sp
}

#[allow(clippy::too_many_arguments)]
fn render_md_spans<'a>(
    spans: &'a [MdSpan],
    size_px: f32,
    line_height: LineHeight,
    force_bold: bool,
    force_italic: bool,
    p: &Palette,
    scope: DocScope,
    doc_id: &'a str,
    anchors: &'a [MdAnchor],
) -> Element<'a, UiAction> {
    render_md_spans_aligned(
        spans,
        size_px,
        line_height,
        force_bold,
        force_italic,
        Horizontal::Left,
        p,
        scope,
        doc_id,
        anchors,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_md_spans_aligned<'a>(
    spans: &'a [MdSpan],
    size_px: f32,
    line_height: LineHeight,
    force_bold: bool,
    force_italic: bool,
    align_x: Horizontal,
    p: &Palette,
    scope: DocScope,
    doc_id: &'a str,
    anchors: &'a [MdAnchor],
) -> Element<'a, UiAction> {
    if spans.is_empty() {
        return text("").size(size_px).into();
    }
    let iced_spans: Vec<iced::widget::text::Span<'a, MdLink, Font>> = spans
        .iter()
        .map(|s| md_span_to_iced(s, p, size_px, force_bold, force_italic))
        .collect();
    let rich_el: Element<'a, MdLink> = selectable_rich_text(iced_spans)
        .size(size_px)
        .line_height(line_height)
        .align_x(align_x)
        .color(p.text_primary)
        .width(Length::Fill)
        .into();
    rich_el.map(move |lnk| match lnk {
        MdLink::SubverseCitation {
            target_id,
            item_handle,
            ..
        } => UiAction::OpenCitation {
            target_id,
            item_handle,
        },
        MdLink::InternalAnchor { anchor } => UiAction::JumpToDocAnchor {
            scope,
            doc_id: doc_id.to_string(),
            target_block_idx: subverse_core::markdown_doc::resolve_md_anchor(anchors, &anchor),
            anchor,
        },
        MdLink::ExternalCopyOnly { url } => UiAction::CopyExternalUrl(url),
    })
}

fn md_align_to_horizontal(align: MdTableAlign) -> Horizontal {
    match align {
        MdTableAlign::None | MdTableAlign::Left => Horizontal::Left,
        MdTableAlign::Center => Horizontal::Center,
        MdTableAlign::Right => Horizontal::Right,
    }
}

fn md_cell_char_len(cell: &MdTableCell) -> usize {
    cell.spans.iter().map(|s| s.text.chars().count()).sum()
}

fn render_md_table<'a>(
    alignments: &'a [MdTableAlign],
    headers: &'a [MdTableCell],
    rows: &'a [MdTableRow],
    p: &Palette,
    scope: DocScope,
    doc_id: &'a str,
    anchors: &'a [MdAnchor],
) -> Element<'a, UiAction> {
    let col_count = headers
        .len()
        .max(alignments.len())
        .max(rows.iter().map(|r| r.cells.len()).max().unwrap_or(0));
    if col_count == 0 {
        return text("").size(13).into();
    }

    let mut col_weights: Vec<u16> = vec![6; col_count];
    for (ci, cell) in headers.iter().enumerate() {
        let len = md_cell_char_len(cell).clamp(6, 36) as u16;
        if len > col_weights[ci] {
            col_weights[ci] = len;
        }
    }
    for row_data in rows {
        for (ci, cell) in row_data.cells.iter().enumerate() {
            if ci < col_count {
                let len = md_cell_char_len(cell).clamp(6, 36) as u16;
                if len > col_weights[ci] {
                    col_weights[ci] = len;
                }
            }
        }
    }

    let mut table_col = column![].spacing(0).width(Length::Fill);

    if !headers.is_empty() {
        let mut h_row = row![].spacing(0).align_y(Alignment::Center).width(Length::Fill);
        for ci in 0..col_count {
            let align_x = md_align_to_horizontal(
                alignments.get(ci).copied().unwrap_or(MdTableAlign::None),
            );
            let cell_el: Element<'a, UiAction> = if let Some(cell) = headers.get(ci) {
                render_md_spans_aligned(
                    &cell.spans,
                    13.0,
                    LineHeight::Relative(1.35),
                    true,
                    false,
                    align_x,
                    p,
                    scope,
                    doc_id,
                    anchors,
                )
            } else {
                text("").size(13).into()
            };
            h_row = h_row.push(
                container(cell_el)
                    .padding([6, 10])
                    .width(Length::FillPortion(col_weights[ci])),
            );
        }
        let header_bg = p.bg_chip;
        table_col = table_col.push(
            container(h_row)
                .width(Length::Fill)
                .style(move |_theme| container::Style {
                    background: Some(header_bg.into()),
                    ..Default::default()
                }),
        );
    }

    for (ri, row_data) in rows.iter().enumerate() {
        if !headers.is_empty() || ri > 0 {
            table_col = table_col.push(horizontal_rule(1));
        }
        let mut b_row = row![].spacing(0).align_y(Alignment::Start).width(Length::Fill);
        for ci in 0..col_count {
            let align_x = md_align_to_horizontal(
                alignments.get(ci).copied().unwrap_or(MdTableAlign::None),
            );
            let cell_el: Element<'a, UiAction> = if let Some(cell) = row_data.cells.get(ci) {
                render_md_spans_aligned(
                    &cell.spans,
                    13.0,
                    LineHeight::Relative(1.4),
                    false,
                    false,
                    align_x,
                    p,
                    scope,
                    doc_id,
                    anchors,
                )
            } else {
                text("").size(13).into()
            };
            b_row = b_row.push(
                container(cell_el)
                    .padding([6, 10])
                    .width(Length::FillPortion(col_weights[ci])),
            );
        }
        let stripe_bg = if ri % 2 == 1 {
            Some(Color {
                a: 0.035,
                ..p.text_primary
            })
        } else {
            None
        };
        table_col = table_col.push(
            container(b_row)
                .width(Length::Fill)
                .style(move |_theme| container::Style {
                    background: stripe_bg.map(Into::into),
                    ..Default::default()
                }),
        );
    }

    let border_color = p.border_subtle;
    let card_bg = p.bg_card;
    container(table_col)
        .width(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(card_bg.into()),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
}

struct WaveformCanvas {
    audio_id: String,
    item_handle: Option<String>,
    duration_ms: u64,
    waveform: Vec<u8>,
    progress: f32,
    dark: bool,
}

impl canvas::Program<UiAction> for WaveformCanvas {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<UiAction>) {
        if let canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event {
            if let Some(pt) = cursor.position_in(bounds) {
                let fraction = (pt.x / bounds.width.max(1.0)).clamp(0.0, 1.0);
                return (
                    canvas::event::Status::Captured,
                    Some(UiAction::SeekAudio {
                        audio_id: self.audio_id.clone(),
                        item_handle: self.item_handle.clone(),
                        duration_ms: self.duration_ms,
                        fraction,
                    }),
                );
            }
        }
        (canvas::event::Status::Ignored, None)
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let p = Palette::for_theme(self.dark);
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let fallback = [35u8; 48];
        let bars: &[u8] = if self.waveform.is_empty() {
            &fallback
        } else {
            self.waveform.as_slice()
        };
        let n = bars.len().max(1);
        let slot_w = bounds.width / (n as f32);
        let bar_w = (slot_w * 0.64).clamp(2.0, 6.0);
        let max_h = (bounds.height - 6.0).max(6.0);
        let mid_y = bounds.height * 0.5;

        for (i, &amp) in bars.iter().enumerate() {
            let frac = (i as f32 + 0.5) / (n as f32);
            let amp_norm = (amp.clamp(8, 100) as f32) / 100.0;
            let h = (amp_norm * max_h).max(4.0);
            let x = (i as f32) * slot_w + (slot_w - bar_w) * 0.5;
            let y = mid_y - h * 0.5;
            let color = if frac <= self.progress {
                p.accent
            } else {
                Color {
                    a: if self.dark { 0.40 } else { 0.35 },
                    ..p.text_muted
                }
            };
            frame.fill_rectangle(Point::new(x, y), Size::new(bar_w, h), color);
        }

        if self.progress > 0.0 && self.progress < 1.0 {
            let px = (self.progress * bounds.width).clamp(1.0, bounds.width - 1.5);
            frame.fill_rectangle(
                Point::new(px, 2.0),
                Size::new(1.5, (bounds.height - 4.0).max(4.0)),
                p.text_primary,
            );
        }

        vec![frame.into_geometry()]
    }
}

pub(crate) fn responds_to_chip<'a>(parent: &'a UiItemRef, dark: bool) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let label = if !parent.author_name.trim().is_empty() && !parent.title.trim().is_empty() {
        format!("↩ Responds to {}: {}", parent.author_name, parent.title)
    } else if !parent.title.trim().is_empty() {
        format!("↩ Responds to {}", parent.title)
    } else {
        format!("↩ Responds to {}", parent.target_id)
    };
    button(
        text(label)
            .size(11)
            .color(p.accent),
    )
    .padding([2, 8])
    .style(subtle_button(dark, false, 6.0))
    .on_press(UiAction::OpenCitation {
        target_id: parent.target_id.clone(),
        item_handle: parent.item_handle.clone(),
    })
    .into()
}

pub(crate) fn scope_rollup_banner<'a>(rollup: &'a ScopeRollup, dark: bool) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let count_lbl = match rollup.child_count {
        0 => "Empty scope".to_string(),
        1 => "1 item".to_string(),
        n => format!("{n} items"),
    };
    let summary_lbl = if rollup.descendant_count > rollup.child_count {
        format!("{count_lbl} ({} total)", rollup.descendant_count)
    } else {
        count_lbl
    };

    let mut top = row![
        text("⑂").size(12).font(EMOJI_FONT).color(p.accent),
        text(summary_lbl).size(11).color(p.text_primary),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if let Some(ref status) = rollup.active_status {
        top = top.push(
            container(text(status.as_str()).size(10).color(p.warn))
                .padding([1, 6])
                .style(chip_box(dark, 4.0)),
        );
    }

    if !rollup.latest_at_display.is_empty() {
        top = top.push(
            text(rollup.latest_at_display.as_str())
                .size(10)
                .color(p.text_muted),
        );
    }

    top = top.push(horizontal_space());
    top = top.push(
        button(text("Open ›").size(11))
            .padding([2, 8])
            .style(subtle_button(dark, true, 6.0))
            .on_press(UiAction::FocusScope {
                target_id: rollup.target_id.clone(),
            }),
    );

    let mut col = column![top].spacing(3).width(Length::Fill);
    if !rollup.latest_preview.is_empty() {
        col = col.push(
            text(rollup.latest_preview.as_str())
                .size(11)
                .color(p.text_muted),
        );
    }

    container(col)
        .padding([6, 10])
        .width(Length::Fill)
        .style(chip_box(dark, 6.0))
        .into()
}

pub(crate) fn inline_respond_box<'a>(
    handle: &str,
    ctx: &UiRenderCtx<'a>,
) -> Option<Element<'a, UiAction>> {
    if ctx.suppress_inline_respond_for.as_deref() == Some(handle) {
        return None;
    }
    let draft = ctx.response_draft.filter(|d| d.target_handle == handle)?;
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);

    let mut col = column![].spacing(7).width(Length::Fill);
    if draft.targets.is_empty() {
        col = col.push(
            row![
                selectable_text("No writable destination weave available.")
                    .size(12)
                    .color(p.danger),
                horizontal_space(),
                button(text("Close").size(11))
                    .padding([3, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::RespondCancel),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    } else {
        if draft.targets.len() > 1 {
            let dest_chips: Vec<Element<'a, UiAction>> = draft
                .targets
                .iter()
                .enumerate()
                .map(|(idx, opt)| {
                    let selected = idx == draft.selected_idx;
                    button(text(opt.label.as_str()).size(11))
                        .padding([3, 8])
                        .style(subtle_button(dark, selected, 6.0))
                        .on_press(UiAction::RespondSelectTarget(idx))
                        .into()
                })
                .collect();
            col = col.push(
                iced::widget::Row::with_children(dest_chips)
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .wrap(),
            );
        }

        let mut input_row = row![
            text_input("Write a response…", &draft.text)
                .size(13)
                .on_input(UiAction::RespondDraftChanged)
                .on_submit(UiAction::RespondSubmitText)
                .width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        if let Some(tos) = ctx.stack_tos {
            input_row = input_row.push(
                button(
                    text(format!("Send ToS ({})", pill_summary_label(tos)))
                        .size(11),
                )
                .padding([5, 10])
                .style(subtle_button(dark, true, 6.0))
                .on_press(UiAction::RespondSubmitStackTos),
            );
        }
        input_row = input_row
            .push(
                button(text("Cancel").size(11))
                    .padding([5, 10])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::RespondCancel),
            )
            .push(
                button(text("Send").size(12))
                    .padding([5, 12])
                    .style(primary_button(dark, 6.0))
                    .on_press(UiAction::RespondSubmitText),
            );
        col = col.push(input_row);

        if let Some(ref err) = draft.error {
            col = col.push(selectable_text(err.as_str()).size(11).color(p.danger));
        }
    }

    Some(
        container(col)
            .padding(10)
            .width(Length::Fill)
            .style(card_box(dark, true, 8.0))
            .into(),
    )
}

pub(crate) fn relations_footer_row<'a>(
    item_handle: Option<&String>,
    item_id: Option<&String>,
    response_count: u32,
    cited_by_count: u32,
    summary_hint: String,
    allow_branch: bool,
    include_inline_respond: bool,
    ctx: &UiRenderCtx<'a>,
) -> Option<Element<'a, UiAction>> {
    let dark = ctx.dark;
    let can_respond = item_handle.is_some() && item_id.is_some();
    let can_branch = allow_branch && item_id.is_some();
    let is_responding_here = item_handle.is_some_and(|h| {
        ctx.suppress_inline_respond_for.as_deref() != Some(h.as_str())
            && ctx
                .response_draft
                .is_some_and(|d| d.target_handle == *h)
    });
    if !can_respond
        && !can_branch
        && (item_id.is_none() || (response_count == 0 && cited_by_count == 0))
        && !(include_inline_respond && is_responding_here)
    {
        return None;
    }
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    if can_respond {
        if let Some(h) = item_handle {
            r = r.push(
                button(text("↩ Respond").size(11))
                    .padding([2, 8])
                    .style(subtle_button(dark, is_responding_here, 6.0))
                    .on_press(UiAction::StartRespond {
                        item_handle: h.clone(),
                        summary: summary_hint.clone(),
                    }),
            );
        }
    }
    if let Some(tid) = item_id {
        if allow_branch {
            r = r.push(
                button(text("⑂ Branch").size(11))
                    .padding([2, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::FocusScope {
                        target_id: tid.clone(),
                    }),
            );
        }
        if response_count > 0 {
            r = r.push(
                button(text(format!("💬 {response_count}")).size(11))
                    .padding([2, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::OpenRelationsModal {
                        target_id: tid.clone(),
                        target_title: summary_hint.clone(),
                    }),
            );
        }
        if cited_by_count > 0 {
            r = r.push(
                button(text(format!("🔗 {cited_by_count}")).size(11))
                    .padding([2, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(UiAction::OpenRelationsModal {
                        target_id: tid.clone(),
                        target_title: summary_hint,
                    }),
            );
        }
    }
    if include_inline_respond {
        if let Some(inline_el) = item_handle.and_then(|h| inline_respond_box(h, ctx)) {
            return Some(column![r, inline_el].spacing(6).width(Length::Fill).into());
        }
    }
    Some(r.into())
}

fn node_summary_hint(tree: &UiTree, node: &UiNode) -> String {
    let raw = match &node.kind {
        UiKind::Document { title, .. } => title.clone(),
        UiKind::Map { title, .. } => {
            if title.trim().is_empty() {
                "Map".to_string()
            } else {
                title.clone()
            }
        }
        UiKind::Audio { title, .. } => title.clone(),
        UiKind::Image { alt, .. } => alt.clone(),
        UiKind::FileAttachment { filename, .. } => filename.clone(),
        UiKind::Text { value, .. } => value.clone(),
        UiKind::Markdown { raw_markdown, .. } => raw_markdown.clone(),
        UiKind::AssociationCard {
            title,
            description,
            type_label,
            ..
        } => title
            .as_deref()
            .or(description.as_deref())
            .or(type_label.as_deref())
            .unwrap_or("Item")
            .to_string(),
        UiKind::Message { content_node, .. } => tree
            .nodes
            .get(*content_node as usize)
            .map(|n| node_summary_hint(tree, n))
            .unwrap_or_else(|| "Message".to_string()),
        _ => "Item".to_string(),
    };
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_duration_ms(ms: u64, round_up_subsecond: bool) -> String {
    let total_secs = if ms == 0 {
        0
    } else if round_up_subsecond && ms < 1000 {
        1
    } else {
        ms / 1000
    };
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}

fn format_speed(speed: f32) -> String {
    if (speed - 1.5).abs() < 0.05 {
        "1.5×".to_string()
    } else if (speed - 2.0).abs() < 0.05 {
        "2×".to_string()
    } else {
        "1×".to_string()
    }
}

fn render_comparison_table<'a>(
    tree: &'a UiTree,
    table_columns: &'a [String],
    items: &'a [u32],
    in_stack_inspector: bool,
    dark: bool,
) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let mut table_rows = column![].spacing(6);

    let mut header = row![container(
        selectable_text("Item")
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
                selectable_text(col_name.as_str())
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(p.accent),
            )
            .width(Length::Fixed(180.0)),
        );
    }
    header = header.push(container(text("")).width(Length::Fixed(128.0)));
    table_rows = table_rows.push(header);

    for item_id in items {
        let Some(item_node) = tree.nodes.get(*item_id as usize) else {
            continue;
        };
        let card_node = match &item_node.kind {
            UiKind::Message { content_node, .. } => tree
                .nodes
                .get(*content_node as usize)
                .unwrap_or(item_node),
            _ => item_node,
        };
        let UiKind::AssociationCard {
            ref title,
            ref type_label,
            ref metric_node,
            ref description,
            ref fields,
            ..
        } = card_node.kind
        else {
            continue;
        };

        let row_title = title
            .as_deref()
            .or(type_label.as_deref())
            .unwrap_or("Record");
        let mut r = row![container(
            selectable_text(row_title).size(12).color(p.text_primary)
        )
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
                container(selectable_text(cell_val).size(12).color(p.text_muted))
                    .width(Length::Fixed(180.0)),
            );
        }

        let mut actions = row![].spacing(4).align_y(Alignment::Center);
        let eff_id = item_node.item_id.as_ref().or(card_node.item_id.as_ref());
        let eff_handle = item_node
            .item_handle
            .as_ref()
            .or(card_node.item_handle.as_ref());
        if !in_stack_inspector {
            if let Some(ref sr) = item_node.scope_rollup {
                actions = actions.push(
                    button(text("Open ›").size(11))
                        .padding([2, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(UiAction::FocusScope {
                            target_id: sr.target_id.clone(),
                        }),
                );
            } else if let Some(tid) = eff_id {
                actions = actions.push(
                    button(text("⑂ Branch").size(11))
                        .padding([2, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(UiAction::FocusScope {
                            target_id: tid.clone(),
                        }),
                );
            }
        }
        if let Some(h) = eff_handle {
            actions = actions.push(plus_stack_button(
                h,
                item_node.on_stack || card_node.on_stack,
                item_node.sealed_in_tos_stream || card_node.sealed_in_tos_stream,
                dark,
            ));
        }
        r = r.push(container(actions).width(Length::Fixed(128.0)));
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

fn push_card_capability_buttons<'a>(
    mut row_el: iced::widget::Row<'a, UiAction>,
    handle_opt: Option<&String>,
    ctx: &UiRenderCtx<'a>,
    dark: bool,
) -> iced::widget::Row<'a, UiAction> {
    let Some(h) = handle_opt else {
        return row_el;
    };
    match ctx.node.handle_is_weave(h) {
        Some(Some(running_wid)) => {
            row_el = row_el.push(
                button(text("Open Weave").size(11))
                    .padding([3, 9])
                    .style(subtle_button(dark, true, 6.0))
                    .on_press(UiAction::OpenRunningWeave(running_wid)),
            );
        }
        Some(None) => {
            row_el = row_el.push(
                button(
                    row![
                        text("▶").size(11).font(EMOJI_FONT),
                        text("Run Weave").size(11),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([3, 9])
                .style(primary_button(dark, 6.0))
                .on_press(UiAction::RunWeaveHandle(h.clone())),
            );
        }
        None => {}
    }
    if ctx.node.handle_has_blob(h) {
        row_el = row_el.push(
            button(
                row![
                    text("📖").size(11).font(EMOJI_FONT),
                    text("Open").size(11),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([3, 9])
            .style(primary_button(dark, 6.0))
            .on_press(UiAction::OpenExternalHandle(h.clone())),
        );
    }
    match ctx.node.handle_pim_kind(h.clone()).as_deref() {
        Some("contact") => {
            row_el = row_el.push(
                button(
                    row![
                        text("📇").size(11).font(EMOJI_FONT),
                        text("Add to Contacts").size(11),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([3, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(UiAction::PresentNativePimHandle(h.clone())),
            );
        }
        Some("calendar_event") => {
            row_el = row_el.push(
                button(
                    row![
                        text("📅").size(11).font(EMOJI_FONT),
                        text("Add to Calendar").size(11),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([3, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(UiAction::PresentNativePimHandle(h.clone())),
            );
        }
        _ => {}
    }
    row_el
}

pub(crate) fn plus_stack_button<'a>(
    handle: &str,
    on_stack: bool,
    sealed: bool,
    dark: bool,
) -> Element<'a, UiAction> {
    if sealed {
        return with_tooltip(
            button(text("✓").size(11).font(Font::MONOSPACE))
                .padding([3, 7])
                .style(subtle_button(dark, true, 6.0))
                .on_press(UiAction::TapHandle(handle.to_string())),
            "Sealed in stream",
            dark,
        );
    }
    let tip = if on_stack {
        "On Stack (click to push again)"
    } else {
        "Push onto Stack (ToS)"
    };
    with_tooltip(
        button(jittered_stack_icon(on_stack, dark))
            .padding([4, 6])
            .style(subtle_button(dark, on_stack, 6.0))
            .on_press(UiAction::TapHandle(handle.to_string())),
        tip,
        dark,
    )
}

fn metric_or_media_node(idx_opt: Option<u32>, tree: &UiTree) -> Option<&UiNode> {
    let idx = idx_opt? as usize;
    tree.nodes.get(idx)
}

pub(crate) fn is_empty_list_summary(type_name: &str, summary: &str) -> bool {
    type_name == "List" && matches!(summary, "0 items" | "0 items (🔳)")
}

pub(crate) fn is_empty_list_pill(pill: &StackPill) -> bool {
    is_empty_list_summary(&pill.type_name, &pill.summary)
}

pub(crate) fn pill_summary_label(pill: &StackPill) -> &str {
    if is_empty_list_pill(pill) {
        "🔳"
    } else {
        pill.summary.as_str()
    }
}

pub(crate) fn format_pill_colon_label(pill: &StackPill) -> String {
    if is_empty_list_pill(pill) {
        "🔳".to_string()
    } else {
        format!("{}: {}", pill.type_name, pill.summary)
    }
}

pub(crate) fn format_pill_paren_label(pill: &StackPill) -> String {
    if is_empty_list_pill(pill) {
        "🔳".to_string()
    } else {
        format!("{} ({})", pill.type_name, pill.summary)
    }
}

pub(crate) fn is_prose_assoc_field(key: &str, node: &UiNode, is_headerless: bool) -> bool {
    match &node.kind {
        UiKind::Markdown { .. } => true,
        UiKind::Text { value, .. } => {
            is_headerless
                || value.contains('\n')
                || value.chars().count() > 48
                || matches!(
                    key.to_ascii_lowercase().as_str(),
                    "text"
                        | "body"
                        | "prompt"
                        | "message"
                        | "caption"
                        | "note"
                        | "description"
                        | "summary"
                        | "comment"
                        | "question"
                )
        }
        _ => false,
    }
}

pub(crate) fn should_hide_adhoc_field_label(key: &str, is_headerless: bool) -> bool {
    is_headerless
        && matches!(
            key.to_ascii_lowercase().as_str(),
            "text"
                | "body"
                | "prompt"
                | "message"
                | "caption"
                | "note"
                | "comment"
                | "image"
                | "images"
                | "photo"
                | "photos"
                | "screenshot"
                | "screenshots"
                | "media"
                | "attachment"
                | "attachments"
                | "file"
                | "files"
                | "audio"
                | "voice"
        )
}

pub(crate) fn scalar_preview(node: &UiNode) -> Option<String> {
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
        UiKind::DrilldownRef {
            type_name, summary, ..
        } if is_empty_list_summary(type_name, summary) => Some("🔳".to_string()),
        UiKind::CollectionView {
            items,
            is_set: false,
            ..
        } if items.is_empty() => Some("🔳".to_string()),
        _ => None,
    }
}

fn file_category_glyph(ext: &str, mime: &str) -> &'static str {
    let e = ext.to_ascii_lowercase();
    let m = mime.to_ascii_lowercase();
    if matches!(e.as_str(), "ods" | "xlsx" | "xls" | "csv" | "tsv")
        || m.contains("spreadsheet")
        || m.contains("excel")
        || m == "text/csv"
    {
        "📊"
    } else if matches!(e.as_str(), "pdf" | "odt" | "docx" | "doc" | "odp" | "pptx" | "epub" | "txt")
        || m.contains("pdf")
        || m.contains("wordprocessing")
        || m.contains("presentation")
        || m.contains("opendocument")
    {
        "📄"
    } else if matches!(e.as_str(), "zip" | "tar" | "gz" | "tgz" | "7z")
        || m.contains("zip")
        || m.contains("tar")
        || m.contains("gzip")
        || m.contains("compressed")
    {
        "📦"
    } else if matches!(e.as_str(), "mp4" | "m4v" | "webm" | "mkv" | "mov") || m.starts_with("video/")
    {
        "🎬"
    } else if matches!(e.as_str(), "mp3" | "ogg" | "oga" | "flac" | "wav") || m.starts_with("audio/")
    {
        "🎵"
    } else {
        "📎"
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

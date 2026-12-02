use iced::advanced::graphics::text::{cosmic_text, font_system};
use iced::widget::{button, container, text, tooltip};
use iced::{Background, Border, Color, Element, Font, Theme};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Once;

/// Primary font family for emoji buttons and standalone icons so `cosmic-text`
/// selects full-color emoji glyphs before monochrome BMP symbol fallbacks.
pub const EMOJI_FONT: Font = Font::with_name("Noto Color Emoji");

/// Creates an `iced::widget::Text` with HarfBuzz + system color-emoji fallback (`Shaping::Advanced`).
pub fn txt<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content).shaping(text::Shaping::Advanced)
}

/// Returns `true` when an OpenType font face uses `COLR` v1 (no COLR v0 base glyphs)
/// without any `CBDT`/`sbix`/`EBDT` bitmap strike, leaving `swash 0.1.x` unable to rasterize
/// beyond empty placeholder outlines.
pub(crate) fn is_unrenderable_colrv1_face(data: &[u8], face_index: u32) -> bool {
    if data.len() < 12 {
        return false;
    }

    let dir_offset = if &data[0..4] == b"ttcf" {
        let num_fonts = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
        let idx = face_index as usize;
        let off_pos = 12usize.saturating_add(idx.saturating_mul(4));
        if idx >= num_fonts || off_pos.saturating_add(4) > data.len() {
            return false;
        }
        u32::from_be_bytes([
            data[off_pos],
            data[off_pos + 1],
            data[off_pos + 2],
            data[off_pos + 3],
        ]) as usize
    } else {
        0usize
    };

    if dir_offset.saturating_add(12) > data.len() {
        return false;
    }

    let num_tables = u16::from_be_bytes([data[dir_offset + 4], data[dir_offset + 5]]) as usize;
    let records_start = dir_offset + 12;
    let records_end = records_start.saturating_add(num_tables.saturating_mul(16));
    if records_end > data.len() {
        return false;
    }

    let mut colr_table: Option<(usize, usize)> = None;
    let mut has_bitmap = false;

    for i in 0..num_tables {
        let rec = records_start + i * 16;
        let tag = &data[rec..rec + 4];
        let offset =
            u32::from_be_bytes([data[rec + 8], data[rec + 9], data[rec + 10], data[rec + 11]])
                as usize;
        let length =
            u32::from_be_bytes([data[rec + 12], data[rec + 13], data[rec + 14], data[rec + 15]])
                as usize;

        if tag == b"COLR" {
            colr_table = Some((offset, length));
        } else if matches!(tag, b"CBDT" | b"sbix" | b"EBDT") {
            has_bitmap = true;
        }
    }

    if let Some((colr_off, colr_len)) = colr_table {
        if !has_bitmap && colr_len >= 4 && colr_off.saturating_add(4) <= data.len() {
            let version = u16::from_be_bytes([data[colr_off], data[colr_off + 1]]);
            let num_base_records = u16::from_be_bytes([data[colr_off + 2], data[colr_off + 3]]);
            return version >= 1 && num_base_records == 0;
        }
    }

    false
}

fn has_noto_color_emoji(db: &cosmic_text::fontdb::Database) -> bool {
    db.faces().any(|f| {
        f.families
            .iter()
            .any(|(name, _)| name == "Noto Color Emoji")
    })
}

fn push_noto_color_emoji_alias(
    db: &mut cosmic_text::fontdb::Database,
    template: &cosmic_text::fontdb::FaceInfo,
) {
    let mut alias = template.clone();
    alias.id = cosmic_text::fontdb::ID::dummy();
    alias.families.push((
        "Noto Color Emoji".to_string(),
        cosmic_text::fontdb::Language::English_UnitedStates,
    ));
    if !alias.post_script_name.contains("Emoji") {
        alias.post_script_name.push_str("-Emoji");
    }
    db.push_face_info(alias);
}

/// Ensures `cosmic-text` never picks an unrenderable COLRv1-only emoji font on Linux,
/// loading a bitmap/COLRv0 color emoji font (or aliasing an installed vector emoji face)
/// so glyph buttons and labels rasterize visibly.
pub fn configure_emoji_fonts() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let Ok(mut fs) = font_system().write() else {
            return;
        };
        let db = fs.raw().db_mut();

        let all_ids: Vec<cosmic_text::fontdb::ID> = db.faces().map(|f| f.id).collect();
        for id in all_ids {
            let unrenderable = db
                .with_face_data(id, is_unrenderable_colrv1_face)
                .unwrap_or(false);
            if unrenderable {
                db.remove_face(id);
            }
        }

        if !has_noto_color_emoji(db) {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(env_path) = std::env::var_os("SUBVERSE_EMOJI_FONT") {
                candidates.push(PathBuf::from(env_path));
            }
            if let Some(proj) = directories::ProjectDirs::from("org", "skyrod", "subverse") {
                candidates.push(proj.data_dir().join("NotoColorEmoji.ttf"));
            }
            candidates.extend([
                PathBuf::from("/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf"),
                PathBuf::from("/usr/share/fonts/noto/NotoColorEmoji.ttf"),
                PathBuf::from("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf"),
                PathBuf::from("/usr/share/fonts/twemoji/TwemojiMozilla.ttf"),
                PathBuf::from("/usr/share/fonts/mozilla-twemoji-fonts/TwemojiMozilla.ttf"),
            ]);

            let mut roots: Vec<PathBuf> = Vec::new();
            if let Some(base) = directories::BaseDirs::new() {
                roots.push(base.home_dir().to_path_buf());
            }
            for extra in [PathBuf::from("/home/v"), PathBuf::from("/opt")] {
                if !roots.contains(&extra) {
                    roots.push(extra);
                }
            }
            for root in roots {
                candidates.push(root.join(
                    "android-studio/plugins/design-tools/resources/layoutlib/data/fonts/NotoColorEmojiLegacy.ttf",
                ));
                candidates.push(root.join(
                    ".local/share/torbrowser/tbb/x86_64/tor-browser/Browser/fonts/NotoColorEmoji.ttf",
                ));
                candidates.push(root.join(
                    ".local/share/torbrowser/tbb/x86_64/tor-browser/Browser/fonts/TwemojiMozilla.ttf",
                ));
            }

            for path in candidates {
                if !path.is_file() {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                if is_unrenderable_colrv1_face(&bytes, 0) {
                    continue;
                }

                let before: HashSet<cosmic_text::fontdb::ID> =
                    db.faces().map(|f| f.id).collect();
                db.load_font_data(bytes);
                let first_added = db
                    .faces()
                    .find(|f| !before.contains(&f.id))
                    .cloned();
                if let Some(face) = first_added {
                    if !has_noto_color_emoji(db) {
                        push_noto_color_emoji_alias(db, &face);
                    }
                    break;
                }
            }
        }

        if !has_noto_color_emoji(db) {
            let fallback_families = [
                "Noto Emoji",
                "Twemoji Mozilla",
                "OpenMoji",
                "EmojiOne",
                "Symbola",
            ];
            let matched = fallback_families.iter().find_map(|target| {
                db.faces()
                    .find(|f| f.families.iter().any(|(name, _)| name == target))
                    .cloned()
            });
            if let Some(face) = matched {
                push_noto_color_emoji_alias(db, &face);
            }
        }
    });
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg_app: Color,
    pub bg_panel: Color,
    pub bg_elevated: Color,
    pub bg_card: Color,
    pub bg_chip: Color,
    pub border_subtle: Color,
    pub text_primary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
}

impl Palette {
    pub fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                bg_app: Color::from_rgb8(13, 17, 23),
                bg_panel: Color::from_rgb8(20, 25, 34),
                bg_elevated: Color::from_rgb8(27, 34, 46),
                bg_card: Color::from_rgb8(24, 30, 41),
                bg_chip: Color::from_rgb8(34, 43, 58),
                border_subtle: Color::from_rgb8(45, 55, 72),
                text_primary: Color::from_rgb8(232, 238, 246),
                text_muted: Color::from_rgb8(146, 160, 182),
                accent: Color::from_rgb8(96, 165, 250),
                accent_soft: Color::from_rgba(0.376, 0.647, 0.980, 0.16),
                ok: Color::from_rgb8(74, 222, 128),
                warn: Color::from_rgb8(251, 191, 36),
                danger: Color::from_rgb8(248, 113, 113),
            }
        } else {
            Self {
                bg_app: Color::from_rgb8(244, 246, 250),
                bg_panel: Color::from_rgb8(255, 255, 255),
                bg_elevated: Color::from_rgb8(237, 241, 247),
                bg_card: Color::from_rgb8(255, 255, 255),
                bg_chip: Color::from_rgb8(229, 235, 244),
                border_subtle: Color::from_rgb8(212, 220, 232),
                text_primary: Color::from_rgb8(20, 26, 36),
                text_muted: Color::from_rgb8(96, 109, 130),
                accent: Color::from_rgb8(37, 99, 235),
                accent_soft: Color::from_rgba(0.145, 0.388, 0.922, 0.12),
                ok: Color::from_rgb8(22, 163, 74),
                warn: Color::from_rgb8(217, 119, 6),
                danger: Color::from_rgb8(220, 38, 38),
            }
        }
    }
}

/// Converts deterministic `type_hue` (`0..360`) into a crisp RGB color for Stack Pills.
pub fn hue_to_color(hue: u16, dark: bool) -> Color {
    let h = (hue % 360) as f32;
    let s: f32 = 0.72;
    let l: f32 = if dark { 0.66 } else { 0.42 };

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    Color::from_rgb(r1 + m, g1 + m, b1 + m)
}

pub fn panel_box(dark: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        container::Style {
            background: Some(Background::Color(p.bg_panel)),
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: 0.0.into(),
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        }
    }
}

pub fn card_box(dark: bool, highlighted: bool, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        container::Style {
            background: Some(Background::Color(p.bg_card)),
            border: Border {
                color: if highlighted {
                    p.accent
                } else {
                    p.border_subtle
                },
                width: if highlighted { 1.5 } else { 1.0 },
                radius: radius.into(),
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        }
    }
}

pub fn chip_box(dark: bool, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        container::Style {
            background: Some(Background::Color(p.bg_chip)),
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: radius.into(),
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        }
    }
}

pub fn subtle_button(
    dark: bool,
    active: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let p = Palette::for_theme(dark);
        let base_bg = if active { p.accent_soft } else { p.bg_elevated };
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => {
                if active {
                    Color {
                        a: 0.28,
                        ..p.accent
                    }
                } else {
                    p.bg_chip
                }
            }
            _ => base_bg,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { p.accent } else { p.text_primary },
            border: Border {
                color: if active { p.accent } else { p.border_subtle },
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

pub fn primary_button(
    dark: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let p = Palette::for_theme(dark);
        let bg = match status {
            button::Status::Hovered => Color {
                a: 0.88,
                ..p.accent
            },
            button::Status::Pressed => Color {
                a: 0.76,
                ..p.accent
            },
            _ => p.accent,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if dark {
                Color::from_rgb8(10, 14, 22)
            } else {
                Color::WHITE
            },
            border: Border {
                color: p.accent,
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

pub fn tooltip_box(dark: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        container::Style {
            background: Some(Background::Color(if dark {
                Color::from_rgb8(13, 17, 24)
            } else {
                Color::from_rgb8(255, 255, 255)
            })),
            border: Border {
                color: p.accent,
                width: 1.0,
                radius: 6.0.into(),
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        }
    }
}

pub fn with_tooltip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    tip_text: impl text::IntoFragment<'a>,
    dark: bool,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(txt(tip_text).size(12)).padding([2, 5]),
        tooltip::Position::Top,
    )
    .gap(6)
    .padding(4)
    .snap_within_viewport(true)
    .style(tooltip_box(dark))
    .into()
}

use iced::advanced::graphics::text::{cosmic_text, font_system};
use iced::advanced::text::Highlighter;
use iced::border;
use iced::widget::{button, canvas, container, text, tooltip, Canvas};
use iced::{
    mouse, Background, Border, Color, Element, Font, Length, Point, Rectangle, Renderer, Shadow,
    Size, Theme, Vector,
};
use subverse_core::CollectionMode;
use std::collections::HashSet;
use std::ops::Range;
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

fn family_has_styles(
    db: &cosmic_text::fontdb::Database,
    fam: &str,
    require_italic: bool,
) -> bool {
    let mut has_reg = false;
    let mut has_bold = false;
    let mut has_italic = false;
    let mut has_bold_italic = false;
    for f in db.faces() {
        if !f.families.iter().any(|(name, _)| name == fam) {
            continue;
        }
        let w = f.weight.0;
        let is_normal_w = (350..=450).contains(&w);
        let is_bold_w = (650..=750).contains(&w);
        match f.style {
            cosmic_text::fontdb::Style::Normal => {
                if is_normal_w {
                    has_reg = true;
                }
                if is_bold_w {
                    has_bold = true;
                }
            }
            cosmic_text::fontdb::Style::Italic | cosmic_text::fontdb::Style::Oblique => {
                if is_normal_w {
                    has_italic = true;
                }
                if is_bold_w {
                    has_bold_italic = true;
                }
            }
        }
    }
    has_reg && has_bold && (!require_italic || (has_italic && has_bold_italic))
}

fn pick_clean_family(
    db: &cosmic_text::fontdb::Database,
    candidates: &[&'static str],
    exclude: &[&str],
) -> Option<&'static str> {
    candidates
        .iter()
        .copied()
        .find(|target| !exclude.contains(target) && family_has_styles(db, target, true))
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .find(|target| !exclude.contains(target) && family_has_styles(db, target, false))
        })
        .or_else(|| {
            candidates.iter().copied().find(|target| {
                !exclude.contains(target)
                    && db
                        .faces()
                        .any(|f| f.families.iter().any(|(name, _)| name == target))
            })
        })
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
                    ".local/share/torbrowser/tbb/x86_64/tor-browser/Browser/fonts/NotoColorEmoji.ttf",
                ));
                candidates.push(root.join(
                    ".local/share/torbrowser/tbb/x86_64/tor-browser/Browser/fonts/TwemojiMozilla.ttf",
                ));
                candidates.push(root.join(
                    "android-studio/plugins/design-tools/resources/layoutlib/data/fonts/NotoColorEmojiLegacy.ttf",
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
                "Apple Color Emoji",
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

        const MONOCHROME_EMOJI_STEALERS: &[&str] = &[
            "DejaVu Sans",
            "DejaVu Sans Condensed",
            "DejaVu Sans Light",
            "DejaVu Sans Mono",
            "FreeSans",
            "FreeMono",
            "Noto Emoji",
            "Symbola",
            "Noto Sans Symbols",
            "Noto Sans Symbols 2",
            "Noto Sans Symbols2",
        ];
        const CLEAN_SANS: &[&str] = &[
            "Open Sans",
            "Inter",
            "Roboto",
            "Carlito",
            "Liberation Sans",
            "Ubuntu",
            "Cantarell",
            "Adwaita Sans",
            "Noto Sans",
        ];
        const CLEAN_MONO: &[&str] = &[
            "Adwaita Mono",
            "JetBrains Mono",
            "Source Code Pro",
            "Liberation Mono",
            "Ubuntu Mono",
            "Noto Sans Mono",
        ];

        let mut pruned_stealers = false;
        // `cosmic-text`'s Linux `common_fallback()` tries `DejaVu Sans`, `FreeSans`,
        // `DejaVu Sans Mono`, `FreeMono`, and `Noto Sans Symbols*` BEFORE `Noto Color Emoji`.
        // Those fonts ship monochrome outline glyphs for emoticons (😀..😱) and BMP emoji
        // (☑, ▶, ☀, ⚡, ⚖, ☯), hijacking color emoji in regular text widgets.
        // When we have a real color emoji font AND clean replacement Sans/Mono families,
        // prune those monochrome emoji-stealing families so fallback reaches `Noto Color Emoji`.
        if has_noto_color_emoji(db) {
            let clean_sans = pick_clean_family(db, CLEAN_SANS, MONOCHROME_EMOJI_STEALERS);
            let clean_mono = pick_clean_family(db, CLEAN_MONO, MONOCHROME_EMOJI_STEALERS);

            if clean_sans.is_some() && clean_mono.is_some() {
                let to_remove: Vec<cosmic_text::fontdb::ID> = db
                    .faces()
                    .filter(|f| {
                        let is_color_alias = f
                            .families
                            .iter()
                            .any(|(name, _)| name == "Noto Color Emoji");
                        !is_color_alias
                            && f.families
                                .iter()
                                .any(|(name, _)| MONOCHROME_EMOJI_STEALERS.contains(&name.as_str()))
                    })
                    .map(|f| f.id)
                    .collect();

                for id in to_remove {
                    db.remove_face(id);
                }
                pruned_stealers = true;
            }
        }

        let stealers_exclude: &[&str] = if pruned_stealers {
            MONOCHROME_EMOJI_STEALERS
        } else {
            &[]
        };

        // Ensure default SansSerif/Monospace resolve to families that ship complete static
        // Regular/Bold/Italic faces in `fontdb`, preventing variable-only fonts (whose Bold
        // faces `fontdb 0.16` registers only at weight 400) from falling back to unrelated
        // weight-700 system fonts like `Comfortaa` or `Source Code Pro`.
        let needs_sans = {
            let cur_sans = db.family_name(&cosmic_text::Family::SansSerif);
            MONOCHROME_EMOJI_STEALERS.contains(&cur_sans) || !family_has_styles(db, cur_sans, true)
        };
        if needs_sans {
            if let Some(sans_fam) = pick_clean_family(db, CLEAN_SANS, stealers_exclude) {
                db.set_sans_serif_family(sans_fam);
            }
        }

        let needs_mono = {
            let cur_mono = db.family_name(&cosmic_text::Family::Monospace);
            MONOCHROME_EMOJI_STEALERS.contains(&cur_mono)
                || !family_has_styles(db, cur_mono, false)
        };
        if needs_mono {
            if let Some(mono_fam) = pick_clean_family(db, CLEAN_MONO, stealers_exclude) {
                db.set_monospace_family(mono_fam);
            }
        }
    });
}

/// Returns `true` when `ch` is an emoji / kcats pictograph that should be rendered with
/// `EMOJI_FONT` in the monospace kcats editor so monochrome code-font glyphs (like `▶` or `☑`)
/// never override full-color emoji.
pub fn is_emoji_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1F000..=0x1FAFF
            | 0x2600..=0x26FF
            | 0x2700..=0x27BF
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x24C2
            | 0x2934..=0x2935
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
    )
}

fn is_emoji_joiner_or_modifier(ch: char) -> bool {
    matches!(
        ch as u32,
        0xFE0F | 0x200D | 0x20E3 | 0xE0020..=0xE007F
    )
}

/// Computes byte ranges of emoji runs within a single line of kcats code.
pub fn find_emoji_ranges(line: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let (start_byte, ch) = chars[i];
        let next_is_fe0f = chars
            .get(i + 1)
            .is_some_and(|&(_, next_ch)| next_ch == '\u{FE0F}');
        if is_emoji_char(ch) || next_is_fe0f {
            let mut end_byte = start_byte + ch.len_utf8();
            i += 1;
            while i < chars.len() {
                let (b, c) = chars[i];
                let following_is_fe0f = chars
                    .get(i + 1)
                    .is_some_and(|&(_, next_ch)| next_ch == '\u{FE0F}');
                if is_emoji_char(c) || is_emoji_joiner_or_modifier(c) || following_is_fe0f {
                    end_byte = b + c.len_utf8();
                    i += 1;
                } else {
                    break;
                }
            }
            ranges.push(start_byte..end_byte);
        } else {
            i += 1;
        }
    }

    ranges
}

/// Custom `text_editor` highlighter that routes emoji runs to `EMOJI_FONT` while leaving
/// ASCII/code tokens in the editor's `Font::MONOSPACE`.
#[derive(Debug, Default)]
pub struct KcatsEmojiHighlighter {
    current_line: usize,
}

impl Highlighter for KcatsEmojiHighlighter {
    type Settings = ();
    type Highlight = bool;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Self::Highlight)>;

    fn new(_settings: &Self::Settings) -> Self {
        Self { current_line: 0 }
    }

    fn update(&mut self, _new_settings: &Self::Settings) {}

    fn change_line(&mut self, line: usize) {
        self.current_line = self.current_line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.current_line += 1;
        find_emoji_ranges(line)
            .into_iter()
            .map(|r| (r, true))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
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
    pub peer_accent: Color,
    pub peer_accent_soft: Color,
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
                peer_accent: Color::from_rgb8(245, 158, 11),
                peer_accent_soft: Color::from_rgba(0.961, 0.620, 0.043, 0.18),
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
                peer_accent: Color::from_rgb8(180, 83, 9),
                peer_accent_soft: Color::from_rgba(0.706, 0.325, 0.035, 0.13),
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

pub fn message_bubble_box(dark: bool, is_own: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        let (bg, border_color, radius) = if is_own {
            let bg = if dark {
                Color::from_rgba(0.22, 0.42, 0.76, 0.28)
            } else {
                Color::from_rgb8(219, 234, 254)
            };
            let bc = if dark {
                Color::from_rgba(0.376, 0.647, 0.980, 0.48)
            } else {
                Color::from_rgba(0.145, 0.388, 0.922, 0.35)
            };
            (
                bg,
                bc,
                border::Radius {
                    top_left: 14.0,
                    top_right: 4.0,
                    bottom_right: 14.0,
                    bottom_left: 14.0,
                },
            )
        } else {
            let bg = if dark { p.bg_elevated } else { Color::WHITE };
            (
                bg,
                p.border_subtle,
                border::Radius {
                    top_left: 4.0,
                    top_right: 14.0,
                    bottom_right: 14.0,
                    bottom_left: 14.0,
                },
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_color,
                width: 1.0,
                radius,
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        }
    }
}

pub fn drop_target_box(dark: bool, active_hover: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        container::Style {
            background: Some(Background::Color(if active_hover {
                Color {
                    a: if dark { 0.14 } else { 0.10 },
                    ..p.accent
                }
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                color: if active_hover {
                    p.accent
                } else {
                    Color {
                        a: 0.45,
                        ..p.accent
                    }
                },
                width: if active_hover { 2.0 } else { 1.0 },
                radius: 8.0.into(),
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

pub fn peer_word_button(
    dark: bool,
    active: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let p = Palette::for_theme(dark);
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Color {
                a: 0.28,
                ..p.peer_accent
            },
            _ => p.peer_accent_soft,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: p.peer_accent,
            border: Border {
                color: p.peer_accent,
                width: if active { 1.5 } else { 1.0 },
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

pub fn floating_pill_box(dark: bool, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let p = Palette::for_theme(dark);
        let bg = if dark {
            Color::from_rgba(0.106, 0.133, 0.180, 0.88)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.90)
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: radius.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.38 } else { 0.14 }),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 8.0,
            },
            text_color: Some(p.text_primary),
        }
    }
}

struct ViewModeIconCanvas {
    mode: CollectionMode,
    color: Color,
}

impl<M> canvas::Program<M> for ViewModeIconCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let c = self.color;

        match self.mode {
            CollectionMode::List => {
                let row_h = (h * 0.15).max(1.8);
                let dot_w = row_h;
                let gap = (w * 0.14).max(1.8);
                let bar_x = dot_w + gap;
                let bar_w = (w - bar_x).max(2.0);
                for frac in [0.14, 0.43, 0.72] {
                    let y = h * frac;
                    frame.fill_rectangle(Point::new(0.0, y), Size::new(dot_w, row_h), c);
                    frame.fill_rectangle(Point::new(bar_x, y), Size::new(bar_w, row_h), c);
                }
            }
            CollectionMode::Grid => {
                let gap = (w * 0.16).max(2.0);
                let cell_w = ((w - gap) * 0.5).max(2.0);
                let cell_h = ((h - gap) * 0.5).max(2.0);
                for (col, row) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    frame.fill_rectangle(
                        Point::new(col * (cell_w + gap), row * (cell_h + gap)),
                        Size::new(cell_w, cell_h),
                        c,
                    );
                }
            }
            CollectionMode::Table => {
                let stroke_w = 1.4;
                let header_h = (h * 0.28).max(3.0);
                // Header bar
                frame.fill_rectangle(Point::new(0.0, 0.5), Size::new(w, header_h), c);
                // Outer frame
                frame.stroke_rectangle(
                    Point::new(0.5, 0.5),
                    Size::new((w - 1.0).max(1.0), (h - 1.0).max(1.0)),
                    canvas::Stroke::default()
                        .with_color(c)
                        .with_width(stroke_w),
                );
                // Middle horizontal divider
                let mid_y = header_h + (h - header_h) * 0.5;
                frame.fill_rectangle(Point::new(0.5, mid_y), Size::new(w - 1.0, 1.1), c);
                // Vertical column divider below header
                let mid_x = w * 0.5;
                frame.fill_rectangle(
                    Point::new(mid_x - 0.55, header_h),
                    Size::new(1.1, (h - header_h - 0.5).max(1.0)),
                    c,
                );
            }
        }

        vec![frame.into_geometry()]
    }
}

/// Crisp 14×14 vector icon for `CollectionMode::{List, Grid, Table}`.
pub fn view_mode_icon<'a, M: 'a>(
    mode: CollectionMode,
    active: bool,
    dark: bool,
) -> Element<'a, M> {
    let p = Palette::for_theme(dark);
    let color = if active { p.accent } else { p.text_muted };
    Canvas::new(ViewModeIconCanvas { mode, color })
        .width(Length::Fixed(14.0))
        .height(Length::Fixed(14.0))
        .into()
}

struct JitteredStackIconCanvas {
    color: Color,
}

impl<M> canvas::Program<M> for JitteredStackIconCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let bar_w = (w * 0.57).max(4.0);
        let bar_h = (h * 0.105).max(1.5);
        let x_starts = [0.10_f32, 0.30, 0.17, 0.33, 0.21];
        let y_tops = [0.12_f32, 0.29, 0.46, 0.63, 0.80];

        for i in 0..5 {
            frame.fill_rectangle(
                Point::new(w * x_starts[i], h * y_tops[i]),
                Size::new(bar_w, bar_h),
                self.color,
            );
        }

        vec![frame.into_geometry()]
    }
}

/// Crisp 5-line X-jittered stack icon representing pushing an item onto the kcats Stack.
pub fn jittered_stack_icon<'a, M: 'a>(active: bool, dark: bool) -> Element<'a, M> {
    let p = Palette::for_theme(dark);
    let color = if active { p.accent } else { p.text_primary };
    Canvas::new(JitteredStackIconCanvas { color })
        .width(Length::Fixed(15.0))
        .height(Length::Fixed(15.0))
        .into()
}

pub fn with_tooltip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    tip_text: impl text::IntoFragment<'a>,
    dark: bool,
) -> Element<'a, Message> {
    with_rich_tooltip(content, txt(tip_text).size(12), dark)
}

pub fn with_rich_tooltip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    tip_content: impl Into<Element<'a, Message>>,
    dark: bool,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(tip_content).padding([4, 6]).max_width(440),
        tooltip::Position::Top,
    )
    .gap(6)
    .padding(4)
    .snap_within_viewport(true)
    .style(tooltip_box(dark))
    .into()
}

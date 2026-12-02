use iced::widget::{button, container, text};
use iced::{Background, Border, Color, Theme};

/// Creates an `iced::widget::Text` with HarfBuzz + system color-emoji fallback (`Shaping::Advanced`).
pub fn txt<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content).shaping(text::Shaping::Advanced)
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

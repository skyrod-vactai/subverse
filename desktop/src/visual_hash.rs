use crate::theme::{chip_box, txt as text, with_tooltip, Palette};
use iced::mouse;
use iced::widget::canvas::{self, LineCap, LineJoin, Path, Stroke};
use iced::widget::{container, mouse_area, Canvas};
use iced::{Color, Element, Font, Length, Point, Rectangle, Size};
use subverse_core::visual_hash::portrait_for_id;
use subverse_core::VisualHashPortrait;

/// Interactive event emitted by clickable/peekable ID badges and copy chips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdBadgeAction {
    PressStart {
        label: String,
        raw_id: String,
        show_portrait: bool,
    },
    PressRelease,
    PressCancel,
    RightClick {
        label: String,
        raw_id: String,
        show_portrait: bool,
    },
}

fn argb_to_color(argb: u32) -> Color {
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let r = ((argb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((argb >> 8) & 0xFF) as f32 / 255.0;
    let b = (argb & 0xFF) as f32 / 255.0;
    Color::from_rgba(r, g, b, a)
}

#[derive(Debug, Clone)]
struct PortraitCanvas {
    portrait: VisualHashPortrait,
}

impl PortraitCanvas {
    fn oval_path(cx: f32, cy: f32, rx: f32, ry: f32, map: &impl Fn(f32, f32) -> Point) -> Path {
        const K: f32 = 0.552_284_8;
        let kx = rx * K;
        let ky = ry * K;
        Path::new(|b| {
            b.move_to(map(cx, cy - ry));
            b.bezier_curve_to(
                map(cx + kx, cy - ry),
                map(cx + rx, cy - ky),
                map(cx + rx, cy),
            );
            b.bezier_curve_to(
                map(cx + rx, cy + ky),
                map(cx + kx, cy + ry),
                map(cx, cy + ry),
            );
            b.bezier_curve_to(
                map(cx - kx, cy + ry),
                map(cx - rx, cy + ky),
                map(cx - rx, cy),
            );
            b.bezier_curve_to(
                map(cx - rx, cy - ky),
                map(cx - kx, cy - ry),
                map(cx, cy - ry),
            );
            b.close();
        })
    }

    fn lower_half_oval_path(
        cx: f32,
        y: f32,
        rx: f32,
        ry: f32,
        map: &impl Fn(f32, f32) -> Point,
    ) -> Path {
        const K: f32 = 0.552_284_8;
        let kx = rx * K;
        let ky = ry * K;
        Path::new(|b| {
            b.move_to(map(cx - rx, y));
            b.bezier_curve_to(
                map(cx - rx, y + ky),
                map(cx - kx, y + ry),
                map(cx, y + ry),
            );
            b.bezier_curve_to(
                map(cx + kx, y + ry),
                map(cx + rx, y + ky),
                map(cx + rx, y),
            );
            b.close();
        })
    }
}

impl<M> canvas::Program<M> for PortraitCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height).max(1.0);
        let s = side / 64.0;
        let ox = (bounds.width - side) * 0.5;
        let oy = (bounds.height - side) * 0.5;
        let pt = |x: f32, y: f32| Point::new(ox + x * s, oy + y * s);

        let round_stroke = |color: Color, width: f32| -> Stroke<'static> {
            Stroke::default()
                .with_color(color)
                .with_width((width * s).max(0.8))
                .with_line_cap(LineCap::Round)
                .with_line_join(LineJoin::Round)
        };

        let bg = argb_to_color(self.portrait.bg_argb);
        let shirt = argb_to_color(self.portrait.shirt_argb);
        let skin = argb_to_color(self.portrait.skin_argb);
        let hair = argb_to_color(self.portrait.hair_argb);
        let ink = argb_to_color(self.portrait.ink_argb);
        let cheek = argb_to_color(self.portrait.cheek_argb);

        // 1. Circular badge backdrop
        frame.fill(&Path::circle(pt(32.0, 32.0), 31.0 * s), bg);

        // 2. Behind hair (sleek bob or wide afro halo)
        match self.portrait.hair_style {
            6 => {
                frame.fill(&Path::circle(pt(32.0, 29.0), 23.5 * s), hair);
            }
            4 => {
                let bob_back = Path::new(|b| {
                    b.move_to(pt(11.0, 28.0));
                    b.bezier_curve_to(pt(11.0, 12.0), pt(53.0, 12.0), pt(53.0, 28.0));
                    b.line_to(pt(53.0, 49.0));
                    b.quadratic_curve_to(pt(47.0, 51.0), pt(45.0, 45.0));
                    b.line_to(pt(45.0, 26.0));
                    b.line_to(pt(19.0, 26.0));
                    b.line_to(pt(19.0, 45.0));
                    b.quadratic_curve_to(pt(17.0, 51.0), pt(11.0, 49.0));
                    b.close();
                });
                frame.fill(&bob_back, hair);
            }
            _ => {}
        }

        // 3. Shoulders strictly clipped inside r = 31 circle
        let shoulders = Path::new(|b| {
            let start_ang = 135.0_f32.to_radians();
            let end_ang = 45.0_f32.to_radians();
            b.move_to(pt(
                32.0 + 31.0 * start_ang.cos(),
                32.0 + 31.0 * start_ang.sin(),
            ));
            b.bezier_curve_to(
                pt(16.0, 49.0),
                pt(48.0, 49.0),
                pt(32.0 + 31.0 * end_ang.cos(), 32.0 + 31.0 * end_ang.sin()),
            );
            for i in 1..=16 {
                let theta = end_ang + (i as f32 / 16.0) * (start_ang - end_ang);
                b.line_to(pt(32.0 + 31.0 * theta.cos(), 32.0 + 31.0 * theta.sin()));
            }
            b.close();
        });
        frame.fill(&shoulders, shirt);

        // 4. Head shape
        match self.portrait.head_shape {
            0 => frame.fill(&Path::circle(pt(32.0, 34.0), 18.5 * s), skin),
            1 => frame.fill(&Self::oval_path(32.0, 34.0, 16.5, 20.0, &pt), skin),
            _ => {
                let squircle = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(14.5, 15.0),
                        Size::new(35.0 * s, 38.0 * s),
                        (12.0 * s).into(),
                    );
                });
                frame.fill(&squircle, skin);
            }
        }

        // 5. Nose / cheek accents
        match self.portrait.accent_style {
            0 => {
                let nose = Path::new(|b| {
                    b.move_to(pt(32.0, 34.5));
                    b.line_to(pt(30.5, 38.0));
                    b.line_to(pt(33.5, 38.0));
                    b.close();
                });
                frame.fill(&nose, Color { a: 0.55, ..ink });
            }
            1 if self.portrait.mouth_style != 3 => {
                let c = Color { a: 0.65, ..cheek };
                frame.fill(&Path::circle(pt(20.5, 38.5), 2.6 * s), c);
                frame.fill(&Path::circle(pt(43.5, 38.5), 2.6 * s), c);
            }
            2 if self.portrait.mouth_style != 3 => {
                let f = Color { a: 0.55, ..ink };
                for (fx, fy) in [(20.0, 38.0), (23.0, 39.5), (44.0, 38.0), (41.0, 39.5)] {
                    frame.fill(&Path::circle(pt(fx, fy), 1.0 * s), f);
                }
            }
            _ => {}
        }

        // 6. Eyes & eyewear
        match self.portrait.eye_style {
            0 => {
                let st = round_stroke(ink, 2.2);
                frame.stroke(&Path::circle(pt(24.5, 32.5), 5.5 * s), st);
                frame.stroke(&Path::circle(pt(39.5, 32.5), 5.5 * s), st);
                frame.stroke(&Path::line(pt(30.0, 32.5), pt(34.0, 32.5)), st);
                frame.fill(&Path::circle(pt(24.5, 32.5), 1.9 * s), ink);
                frame.fill(&Path::circle(pt(39.5, 32.5), 1.9 * s), ink);
            }
            1 => {
                let st = round_stroke(ink, 2.2);
                let l_lens = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(19.0, 28.0),
                        Size::new(10.5 * s, 8.0 * s),
                        (2.0 * s).into(),
                    );
                });
                let r_lens = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(34.5, 28.0),
                        Size::new(10.5 * s, 8.0 * s),
                        (2.0 * s).into(),
                    );
                });
                frame.stroke(&l_lens, st);
                frame.stroke(&r_lens, st);
                frame.stroke(&Path::line(pt(29.5, 32.0), pt(34.5, 32.0)), st);
                frame.fill(&Path::circle(pt(24.2, 32.0), 1.8 * s), ink);
                frame.fill(&Path::circle(pt(39.8, 32.0), 1.8 * s), ink);
            }
            2 => {
                let l_sun = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(17.5, 27.5),
                        Size::new(12.5 * s, 8.5 * s),
                        (3.0 * s).into(),
                    );
                });
                let r_sun = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(34.0, 27.5),
                        Size::new(12.5 * s, 8.5 * s),
                        (3.0 * s).into(),
                    );
                });
                frame.fill(&l_sun, ink);
                frame.fill(&r_sun, ink);
                frame.stroke(
                    &Path::line(pt(30.0, 30.5), pt(34.0, 30.5)),
                    round_stroke(ink, 2.5),
                );
                frame.stroke(
                    &Path::line(pt(20.0, 29.0), pt(24.0, 34.0)),
                    round_stroke(Color::from_rgba(1.0, 1.0, 1.0, 0.45), 1.4),
                );
            }
            3 => {
                frame.fill(&Path::circle(pt(24.5, 32.0), 2.6 * s), ink);
                let wink = Path::new(|b| {
                    b.move_to(pt(35.5, 32.5));
                    b.quadratic_curve_to(pt(39.5, 28.0), pt(43.5, 32.5));
                });
                frame.stroke(&wink, round_stroke(ink, 2.4));
            }
            4 => {
                frame.fill(&Path::circle(pt(24.5, 32.0), 3.4 * s), ink);
                frame.fill(&Path::circle(pt(39.5, 32.0), 3.4 * s), ink);
                frame.fill(&Path::circle(pt(25.5, 30.8), 1.2 * s), Color::WHITE);
                frame.fill(&Path::circle(pt(40.5, 30.8), 1.2 * s), Color::WHITE);
            }
            5 => {
                let st = round_stroke(ink, 2.4);
                let l_arc = Path::new(|b| {
                    b.move_to(pt(20.5, 33.5));
                    b.quadratic_curve_to(pt(24.5, 28.0), pt(28.5, 33.5));
                });
                let r_arc = Path::new(|b| {
                    b.move_to(pt(35.5, 33.5));
                    b.quadratic_curve_to(pt(39.5, 28.0), pt(43.5, 33.5));
                });
                frame.stroke(&l_arc, st);
                frame.stroke(&r_arc, st);
            }
            6 => {
                let st = round_stroke(ink, 2.2);
                frame.stroke(&Path::line(pt(20.0, 31.0), pt(29.0, 31.0)), st);
                frame.fill(&Self::lower_half_oval_path(24.5, 31.0, 3.5, 3.5, &pt), ink);
                frame.stroke(&Path::line(pt(35.0, 31.0), pt(44.0, 31.0)), st);
                frame.fill(&Self::lower_half_oval_path(39.5, 31.0, 3.5, 3.5, &pt), ink);
            }
            _ => {
                let st = round_stroke(ink, 2.2);
                let l_brow = Path::new(|b| {
                    b.move_to(pt(20.0, 27.0));
                    b.quadratic_curve_to(pt(24.5, 25.0), pt(28.5, 27.5));
                });
                let r_brow = Path::new(|b| {
                    b.move_to(pt(35.5, 27.5));
                    b.quadratic_curve_to(pt(39.5, 25.0), pt(44.0, 27.0));
                });
                frame.stroke(&l_brow, st);
                frame.stroke(&r_brow, st);
                frame.fill(&Path::circle(pt(24.5, 32.5), 2.4 * s), ink);
                frame.fill(&Path::circle(pt(39.5, 32.5), 2.4 * s), ink);
            }
        }

        // 7. Mouth / beard
        match self.portrait.mouth_style {
            0 => {
                let smile = Path::new(|b| {
                    b.move_to(pt(25.5, 41.5));
                    b.quadratic_curve_to(pt(32.0, 46.5), pt(38.5, 41.5));
                });
                frame.stroke(&smile, round_stroke(ink, 2.4));
            }
            1 => {
                frame.fill(&Self::lower_half_oval_path(32.0, 40.0, 7.0, 6.5, &pt), ink);
            }
            2 => {
                let stache = Path::new(|b| {
                    b.move_to(pt(20.0, 42.5));
                    b.quadratic_curve_to(pt(26.0, 37.0), pt(32.0, 41.5));
                    b.quadratic_curve_to(pt(38.0, 37.0), pt(44.0, 42.5));
                    b.quadratic_curve_to(pt(38.0, 44.0), pt(32.0, 42.0));
                    b.quadratic_curve_to(pt(26.0, 44.0), pt(20.0, 42.5));
                    b.close();
                });
                frame.fill(&stache, hair);
                let smile = Path::new(|b| {
                    b.move_to(pt(28.0, 45.5));
                    b.quadratic_curve_to(pt(32.0, 47.5), pt(36.0, 45.5));
                });
                frame.stroke(&smile, round_stroke(ink, 1.8));
            }
            3 => {
                let beard = Path::new(|b| {
                    b.move_to(pt(16.0, 36.0));
                    b.bezier_curve_to(pt(16.0, 55.0), pt(48.0, 55.0), pt(48.0, 36.0));
                    b.bezier_curve_to(pt(44.0, 40.0), pt(39.0, 40.0), pt(32.0, 40.0));
                    b.bezier_curve_to(pt(25.0, 40.0), pt(20.0, 40.0), pt(16.0, 36.0));
                    b.close();
                });
                frame.fill(&beard, hair);
                frame.fill(
                    &Self::lower_half_oval_path(32.0, 42.5, 6.0, 4.5, &pt),
                    skin,
                );
            }
            4 => {
                let cat_mouth = Path::new(|b| {
                    b.move_to(pt(25.5, 42.0));
                    b.quadratic_curve_to(pt(28.8, 45.0), pt(32.0, 42.0));
                    b.quadratic_curve_to(pt(35.2, 45.0), pt(38.5, 42.0));
                });
                frame.stroke(&cat_mouth, round_stroke(ink, 2.2));
            }
            _ => {
                frame.fill(&Self::oval_path(32.0, 43.0, 3.2, 4.0, &pt), ink);
            }
        }

        // 8. Front hair / cap
        match self.portrait.hair_style {
            0 => {
                let swoop = Path::new(|b| {
                    b.move_to(pt(14.0, 29.0));
                    b.bezier_curve_to(pt(14.0, 14.0), pt(50.0, 14.0), pt(50.0, 28.0));
                    b.bezier_curve_to(pt(44.0, 21.0), pt(31.0, 20.0), pt(21.0, 27.0));
                    b.bezier_curve_to(pt(17.0, 29.0), pt(14.0, 29.0), pt(14.0, 29.0));
                    b.close();
                });
                frame.fill(&swoop, hair);
            }
            1 => {
                frame.fill(&Path::circle(pt(32.0, 10.5), 7.0 * s), hair);
                let band = Path::new(|b| {
                    b.move_to(pt(15.0, 26.0));
                    b.bezier_curve_to(pt(18.0, 15.0), pt(46.0, 15.0), pt(49.0, 26.0));
                    b.bezier_curve_to(pt(40.0, 22.0), pt(24.0, 22.0), pt(15.0, 26.0));
                    b.close();
                });
                frame.fill(&band, hair);
            }
            2 => {
                frame.fill(&Path::circle(pt(15.0, 18.0), 8.0 * s), hair);
                frame.fill(&Path::circle(pt(49.0, 18.0), 8.0 * s), hair);
                let bangs = Path::new(|b| {
                    b.move_to(pt(17.0, 24.0));
                    b.quadratic_curve_to(pt(32.0, 18.0), pt(47.0, 24.0));
                    b.quadratic_curve_to(pt(32.0, 23.0), pt(17.0, 24.0));
                    b.close();
                });
                frame.fill(&bangs, hair);
            }
            3 => {
                let spikes = Path::new(|b| {
                    b.move_to(pt(15.0, 27.0));
                    b.line_to(pt(18.0, 12.0));
                    b.line_to(pt(26.0, 19.0));
                    b.line_to(pt(32.0, 9.0));
                    b.line_to(pt(38.0, 19.0));
                    b.line_to(pt(46.0, 12.0));
                    b.line_to(pt(49.0, 27.0));
                    b.line_to(pt(40.0, 22.0));
                    b.line_to(pt(24.0, 22.0));
                    b.close();
                });
                frame.fill(&spikes, hair);
            }
            4 => {
                let fringe = Path::new(|b| {
                    b.move_to(pt(15.0, 24.0));
                    b.quadratic_curve_to(pt(32.0, 16.0), pt(49.0, 24.0));
                    b.line_to(pt(47.0, 26.0));
                    b.quadratic_curve_to(pt(32.0, 21.0), pt(17.0, 26.0));
                    b.close();
                });
                frame.fill(&fringe, hair);
            }
            5 => {
                frame.fill(&Path::circle(pt(32.0, 8.5), 4.5 * s), hair);
                let dome = Path::new(|b| {
                    b.move_to(pt(14.0, 25.0));
                    b.bezier_curve_to(pt(14.0, 12.0), pt(50.0, 12.0), pt(50.0, 25.0));
                    b.close();
                });
                frame.fill(&dome, shirt);
                let cuff = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(13.0, 21.5),
                        Size::new(38.0 * s, 5.5 * s),
                        (2.75 * s).into(),
                    );
                });
                frame.fill(&cuff, hair);
            }
            6 => {
                let edge = Path::new(|b| {
                    b.move_to(pt(17.0, 24.0));
                    b.quadratic_curve_to(pt(32.0, 18.0), pt(47.0, 24.0));
                });
                frame.stroke(&edge, round_stroke(hair, 3.0));
            }
            _ => {
                let flattop = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(16.0, 10.5),
                        Size::new(32.0 * s, 12.5 * s),
                        (3.5 * s).into(),
                    );
                });
                frame.fill(&flattop, hair);
            }
        }

        vec![frame.into_geometry()]
    }
}

/// Non-interactive Expanded Beam+ Portrait canvas for any Subverse Root ID.
pub fn visual_hash_avatar<'a, M: 'a>(root_id: &str, size: f32) -> Element<'a, M> {
    let portrait = portrait_for_id(root_id);
    Canvas::new(PortraitCanvas { portrait })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// Click-to-copy, hold-or-right-click-to-peek Root ID portrait badge.
pub fn visual_hash_badge<'a, M: Clone + 'a>(
    root_id: &str,
    label: &str,
    size: f32,
    dark: bool,
    map: impl Fn(IdBadgeAction) -> M + 'a,
) -> Element<'a, M> {
    let avatar = visual_hash_avatar(root_id, size);
    let area = mouse_area(avatar)
        .on_press(map(IdBadgeAction::PressStart {
            label: label.to_string(),
            raw_id: root_id.to_string(),
            show_portrait: true,
        }))
        .on_release(map(IdBadgeAction::PressRelease))
        .on_right_press(map(IdBadgeAction::RightClick {
            label: label.to_string(),
            raw_id: root_id.to_string(),
            show_portrait: true,
        }))
        .on_exit(map(IdBadgeAction::PressCancel))
        .interaction(mouse::Interaction::Pointer);

    with_tooltip(
        area,
        format!("Click to copy {label} · Hold or right-click to inspect"),
        dark,
    )
}

/// Compact click-to-copy, hold-or-right-click-to-peek pill for non-portrait IDs (Stream ID / PeerId).
pub fn copy_id_chip<'a, M: Clone + 'a>(
    raw_id: &str,
    label: &str,
    chip_text: &str,
    dark: bool,
    map: impl Fn(IdBadgeAction) -> M + 'a,
) -> Element<'a, M> {
    let p = Palette::for_theme(dark);
    let chip = container(
        text(chip_text.to_string())
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted),
    )
    .padding([3, 8])
    .style(chip_box(dark, 6.0));

    let area = mouse_area(chip)
        .on_press(map(IdBadgeAction::PressStart {
            label: label.to_string(),
            raw_id: raw_id.to_string(),
            show_portrait: false,
        }))
        .on_release(map(IdBadgeAction::PressRelease))
        .on_right_press(map(IdBadgeAction::RightClick {
            label: label.to_string(),
            raw_id: raw_id.to_string(),
            show_portrait: false,
        }))
        .on_exit(map(IdBadgeAction::PressCancel))
        .interaction(mouse::Interaction::Pointer);

    with_tooltip(
        area,
        format!("Click to copy {label} · Hold or right-click to inspect"),
        dark,
    )
}

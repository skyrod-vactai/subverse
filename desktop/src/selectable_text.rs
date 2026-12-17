use iced::advanced::clipboard::{self, Clipboard};
use iced::advanced::graphics::text::{cosmic_text, Paragraph as GraphicsParagraph};
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::text::{self, LineHeight, Paragraph as _, Shaping, Span, Text, Wrapping};
use iced::advanced::widget::operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{mouse, Shell, Widget};
use iced::alignment;
use iced::event::{self, Event};
use iced::keyboard;
use iced::keyboard::key;
use iced::widget::text::{Catalog, Style, StyleFn};
use iced::{
    Background, Border, Color, Element, Font, Length, Pixels, Point, Rectangle, Shadow, Size,
    Theme, Vector,
};
use std::time::{Duration, Instant};

const MULTI_CLICK_TIMEOUT: Duration = Duration::from_millis(400);
const MULTI_CLICK_MAX_DIST: f32 = 4.0;
const DRAG_DEADBAND_PX: f32 = 3.0;
const CONTEXT_MENU_WIDTH: f32 = 128.0;
const CONTEXT_MENU_ITEM_HEIGHT: f32 = 28.0;
const CONTEXT_MENU_PAD_V: f32 = 4.0;
const CONTEXT_MENU_PAD_H: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DragMode {
    #[default]
    Char,
    Word {
        anchor_start: cosmic_text::Cursor,
        anchor_end: cosmic_text::Cursor,
    },
    Line {
        anchor_line: usize,
    },
}

#[derive(Debug, Clone, Copy)]
struct LastClick {
    pos: Point,
    time: Instant,
    count: u8,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ContextMenuState {
    rel_pos: Point,
    hovered_idx: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct SelectionState {
    pub(crate) focused: bool,
    pub(crate) selection: Option<(cosmic_text::Cursor, cosmic_text::Cursor)>,
    pub(crate) dragging: bool,
    pub(crate) drag_started: bool,
    pub(crate) press_origin: Option<Point>,
    pub(crate) drag_mode: DragMode,
    last_click: Option<LastClick>,
    pub(crate) modifiers: keyboard::Modifiers,
    pub(crate) context_menu: Option<ContextMenuState>,
}

impl SelectionState {
    pub(crate) fn clear(&mut self) {
        self.focused = false;
        self.selection = None;
        self.dragging = false;
        self.drag_started = false;
        self.press_origin = None;
        self.drag_mode = DragMode::Char;
        self.context_menu = None;
    }

    fn has_active_state(&self) -> bool {
        self.focused
            || self.selection.is_some()
            || self.dragging
            || self.drag_started
            || self.context_menu.is_some()
    }

    fn register_click(&mut self, pos: Point) -> u8 {
        let now = Instant::now();
        let count = match self.last_click {
            Some(prev)
                if now.saturating_duration_since(prev.time) <= MULTI_CLICK_TIMEOUT
                    && pos.distance(prev.pos) <= MULTI_CLICK_MAX_DIST =>
            {
                match prev.count {
                    1 => 2,
                    2 => 3,
                    _ => 1,
                }
            }
            _ => 1,
        };
        self.last_click = Some(LastClick {
            pos,
            time: now,
            count,
        });
        count
    }
}

pub(crate) fn paragraph_origin(bounds: Rectangle, paragraph: &GraphicsParagraph) -> Point {
    let min = paragraph.min_bounds();
    let origin_x = match paragraph.horizontal_alignment() {
        alignment::Horizontal::Left => bounds.x,
        alignment::Horizontal::Center => bounds.center_x() - min.width / 2.0,
        alignment::Horizontal::Right => bounds.x + bounds.width - min.width,
    };
    let origin_y = match paragraph.vertical_alignment() {
        alignment::Vertical::Top => bounds.y,
        alignment::Vertical::Center => bounds.center_y() - min.height / 2.0,
        alignment::Vertical::Bottom => bounds.y + bounds.height - min.height,
    };
    Point::new(origin_x, origin_y)
}

pub(crate) fn normalized_range(
    anchor: cosmic_text::Cursor,
    focus: cosmic_text::Cursor,
) -> Option<(cosmic_text::Cursor, cosmic_text::Cursor)> {
    let a = (anchor.line, anchor.index);
    let b = (focus.line, focus.index);
    if a == b {
        None
    } else if a < b {
        Some((anchor, focus))
    } else {
        Some((focus, anchor))
    }
}

pub(crate) fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(crate) fn buffer_start_cursor() -> cosmic_text::Cursor {
    cosmic_text::Cursor::new(0, 0)
}

pub(crate) fn buffer_end_cursor(buffer: &cosmic_text::Buffer) -> cosmic_text::Cursor {
    if buffer.lines.is_empty() {
        return cosmic_text::Cursor::new(0, 0);
    }
    let last_line = buffer.lines.len() - 1;
    cosmic_text::Cursor::new(last_line, buffer.lines[last_line].text().len())
}

pub(crate) fn hit_clamped(
    buffer: &cosmic_text::Buffer,
    local: Point,
) -> Option<cosmic_text::Cursor> {
    if buffer.lines.is_empty() {
        return None;
    }
    buffer.hit(local.x, local.y).or_else(|| {
        Some(if local.y <= 0.0 {
            buffer_start_cursor()
        } else {
            buffer_end_cursor(buffer)
        })
    })
}

fn char_bucket(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' || c == '-' {
        1
    } else {
        2
    }
}

pub(crate) fn word_bounds_at(line_text: &str, byte_idx: usize) -> (usize, usize) {
    let chars: Vec<(usize, char)> = line_text.char_indices().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let target_idx = if byte_idx >= line_text.len() {
        chars.len() - 1
    } else {
        chars
            .iter()
            .position(|&(start, ch)| byte_idx >= start && byte_idx < start + ch.len_utf8())
            .unwrap_or(chars.len() - 1)
    };
    let bucket = char_bucket(chars[target_idx].1);
    let mut lo = target_idx;
    while lo > 0 && char_bucket(chars[lo - 1].1) == bucket {
        lo -= 1;
    }
    let mut hi = target_idx + 1;
    while hi < chars.len() && char_bucket(chars[hi].1) == bucket {
        hi += 1;
    }
    let start_byte = chars[lo].0;
    let end_byte = if hi < chars.len() {
        chars[hi].0
    } else {
        line_text.len()
    };
    (start_byte, end_byte)
}

pub(crate) fn line_bounds(
    buffer: &cosmic_text::Buffer,
    line_i: usize,
) -> (cosmic_text::Cursor, cosmic_text::Cursor) {
    if buffer.lines.is_empty() {
        return (cosmic_text::Cursor::new(0, 0), cosmic_text::Cursor::new(0, 0));
    }
    let clamped_line = line_i.min(buffer.lines.len() - 1);
    let len = buffer.lines[clamped_line].text().len();
    (
        cosmic_text::Cursor::new(clamped_line, 0),
        cosmic_text::Cursor::new(clamped_line, len),
    )
}

pub(crate) fn extract_selection_text(
    buffer: &cosmic_text::Buffer,
    selection: Option<(cosmic_text::Cursor, cosmic_text::Cursor)>,
) -> Option<String> {
    let (anchor, focus) = selection?;
    let (start, end) = normalized_range(anchor, focus)?;
    if buffer.lines.is_empty() {
        return None;
    }
    let last_line = buffer.lines.len() - 1;
    let s_line = start.line.min(last_line);
    let e_line = end.line.min(last_line);
    if s_line > e_line {
        return None;
    }
    let mut out = String::new();
    for line_i in s_line..=e_line {
        if line_i > s_line {
            out.push('\n');
        }
        let line_text = buffer.lines[line_i].text();
        let from = if line_i == s_line {
            clamp_char_boundary(line_text, start.index)
        } else {
            0
        };
        let to = if line_i == e_line {
            clamp_char_boundary(line_text, end.index)
        } else {
            line_text.len()
        };
        if from < to {
            out.push_str(&line_text[from..to]);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) fn selection_rects(
    buffer: &cosmic_text::Buffer,
    origin: Point,
    selection: Option<(cosmic_text::Cursor, cosmic_text::Cursor)>,
) -> Vec<Rectangle> {
    let Some((anchor, focus)) = selection else {
        return Vec::new();
    };
    let Some((start, end)) = normalized_range(anchor, focus) else {
        return Vec::new();
    };
    let hl_start =
        cosmic_text::Cursor::new_with_affinity(start.line, start.index, cosmic_text::Affinity::After);
    let hl_end =
        cosmic_text::Cursor::new_with_affinity(end.line, end.index, cosmic_text::Affinity::Before);

    let mut rects = Vec::new();
    for run in buffer.layout_runs() {
        if let Some((x, w)) = run.highlight(hl_start, hl_end) {
            if w > 0.0 {
                rects.push(Rectangle::new(
                    Point::new(origin.x + x, origin.y + run.line_top),
                    Size::new(w, run.line_height),
                ));
            }
        } else if run.glyphs.is_empty() && run.line_i >= start.line && run.line_i < end.line {
            rects.push(Rectangle::new(
                Point::new(origin.x, origin.y + run.line_top),
                Size::new(4.0, run.line_height),
            ));
        }
    }
    rects
}

fn default_selection_color(theme: &Theme) -> Color {
    let mut c = theme.extended_palette().primary.base.color;
    c.a = 0.35;
    c
}

fn select_all_buffer(buffer: &cosmic_text::Buffer, sel: &mut SelectionState, clipboard: &mut dyn Clipboard) {
    if buffer.lines.is_empty() {
        return;
    }
    let start = buffer_start_cursor();
    let end = buffer_end_cursor(buffer);
    sel.selection = Some((start, end));
    sel.focused = true;
    if let Some(txt) = extract_selection_text(buffer, sel.selection) {
        clipboard.write(clipboard::Kind::Primary, txt);
    }
}

fn draw_selection_quads<Renderer: renderer::Renderer>(
    renderer: &mut Renderer,
    buffer: &cosmic_text::Buffer,
    origin: Point,
    selection: Option<(cosmic_text::Cursor, cosmic_text::Cursor)>,
    viewport: &Rectangle,
    color: Color,
) {
    for rect in selection_rects(buffer, origin, selection) {
        if let Some(clipped) = rect.intersection(viewport) {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: clipped,
                    ..renderer::Quad::default()
                },
                color,
            );
        }
    }
}

enum EventStep {
    /// Single non-shift click inside widget bounds at buffer-local coordinates.
    SinglePressInside(Point),
    /// Left mouse moved past drag deadband (should cancel any pending link click).
    DragActivated,
    /// Left mouse released without dragging past deadband at current cursor position.
    ClickReleased(Option<Point>),
    /// Cleared / unfocused (should also clear any pending link click).
    Cleared,
    Other,
}

fn handle_selection_event(
    sel: &mut SelectionState,
    paragraph: &GraphicsParagraph,
    bounds: Rectangle,
    event: &Event,
    cursor: mouse::Cursor,
    clipboard: &mut dyn Clipboard,
) -> (event::Status, EventStep) {
    let buffer = paragraph.buffer();
    let origin = paragraph_origin(bounds, paragraph);

    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
            sel.modifiers = *mods;
            (event::Status::Ignored, EventStep::Other)
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
            if cursor.position_in(bounds).is_some() {
                if let Some(abs_pos) = cursor.position() {
                    sel.context_menu = None;
                    let local = Point::new(abs_pos.x - origin.x, abs_pos.y - origin.y);
                    let count = sel.register_click(abs_pos);
                    sel.focused = true;

                    if let Some(hit) = hit_clamped(buffer, local) {
                        if count == 1 && sel.modifiers.shift() {
                            if let Some((anchor, _)) = sel.selection {
                                sel.selection = Some((anchor, hit));
                                sel.dragging = true;
                                sel.drag_started = true;
                                sel.press_origin = Some(abs_pos);
                                sel.drag_mode = DragMode::Char;
                                return (event::Status::Captured, EventStep::Other);
                            }
                        }
                        match count {
                            1 => {
                                sel.selection = Some((hit, hit));
                                sel.dragging = true;
                                sel.drag_started = false;
                                sel.press_origin = Some(abs_pos);
                                sel.drag_mode = DragMode::Char;
                                return (
                                    event::Status::Captured,
                                    EventStep::SinglePressInside(local),
                                );
                            }
                            2 => {
                                let line_text = buffer
                                    .lines
                                    .get(hit.line)
                                    .map(|l| l.text())
                                    .unwrap_or("");
                                let (ws, we) = word_bounds_at(line_text, hit.index);
                                let anchor_start = cosmic_text::Cursor::new(hit.line, ws);
                                let anchor_end = cosmic_text::Cursor::new(hit.line, we);
                                sel.selection = Some((anchor_start, anchor_end));
                                sel.dragging = true;
                                sel.drag_started = true;
                                sel.press_origin = Some(abs_pos);
                                sel.drag_mode = DragMode::Word {
                                    anchor_start,
                                    anchor_end,
                                };
                                return (event::Status::Captured, EventStep::DragActivated);
                            }
                            _ => {
                                let (ls, le) = line_bounds(buffer, hit.line);
                                sel.selection = Some((ls, le));
                                sel.dragging = true;
                                sel.drag_started = true;
                                sel.press_origin = Some(abs_pos);
                                sel.drag_mode = DragMode::Line {
                                    anchor_line: hit.line,
                                };
                                return (event::Status::Captured, EventStep::DragActivated);
                            }
                        }
                    } else {
                        return (event::Status::Captured, EventStep::SinglePressInside(local));
                    }
                }
            }
            if sel.has_active_state() {
                sel.clear();
                return (event::Status::Ignored, EventStep::Cleared);
            }
            (event::Status::Ignored, EventStep::Cleared)
        }
        Event::Mouse(mouse::Event::CursorMoved { .. }) => {
            if !sel.dragging {
                return (event::Status::Ignored, EventStep::Other);
            }
            let mut activated = false;
            if let Some(abs_pos) = cursor.position() {
                if !sel.drag_started {
                    let moved_enough = sel
                        .press_origin
                        .is_some_and(|orig| abs_pos.distance(orig) > DRAG_DEADBAND_PX);
                    if !moved_enough {
                        return (event::Status::Captured, EventStep::Other);
                    }
                    sel.drag_started = true;
                    activated = true;
                }
                let local = Point::new(abs_pos.x - origin.x, abs_pos.y - origin.y);
                if let Some(hit) = hit_clamped(buffer, local) {
                    match sel.drag_mode {
                        DragMode::Char => {
                            if let Some((anchor, _)) = sel.selection {
                                sel.selection = Some((anchor, hit));
                            }
                        }
                        DragMode::Word {
                            anchor_start,
                            anchor_end,
                        } => {
                            let line_text = buffer
                                .lines
                                .get(hit.line)
                                .map(|l| l.text())
                                .unwrap_or("");
                            let (ws, we) = word_bounds_at(line_text, hit.index);
                            let h_pos = (hit.line, hit.index);
                            let a_start = (anchor_start.line, anchor_start.index);
                            let a_end = (anchor_end.line, anchor_end.index);
                            if h_pos < a_start {
                                sel.selection =
                                    Some((anchor_end, cosmic_text::Cursor::new(hit.line, ws)));
                            } else if h_pos > a_end {
                                sel.selection =
                                    Some((anchor_start, cosmic_text::Cursor::new(hit.line, we)));
                            } else {
                                sel.selection = Some((anchor_start, anchor_end));
                            }
                        }
                        DragMode::Line { anchor_line } => {
                            let min_line = anchor_line.min(hit.line);
                            let max_line = anchor_line.max(hit.line);
                            let (ls, _) = line_bounds(buffer, min_line);
                            let (_, le) = line_bounds(buffer, max_line);
                            sel.selection = Some((ls, le));
                        }
                    }
                }
            }
            (
                event::Status::Captured,
                if activated {
                    EventStep::DragActivated
                } else {
                    EventStep::Other
                },
            )
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            if sel.dragging {
                let was_dragged = sel.drag_started;
                sel.dragging = false;
                sel.drag_started = false;
                sel.press_origin = None;
                if let Some(txt) = extract_selection_text(buffer, sel.selection) {
                    clipboard.write(clipboard::Kind::Primary, txt);
                }
                let step = if !was_dragged {
                    let local = cursor
                        .position()
                        .map(|p| Point::new(p.x - origin.x, p.y - origin.y));
                    EventStep::ClickReleased(local)
                } else {
                    EventStep::Cleared
                };
                return (event::Status::Captured, step);
            }
            (event::Status::Ignored, EventStep::Cleared)
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
            if let Some(rel) = cursor.position_in(bounds) {
                sel.focused = true;
                sel.context_menu = Some(ContextMenuState {
                    rel_pos: rel,
                    hovered_idx: None,
                });
                (event::Status::Captured, EventStep::Other)
            } else {
                if sel.has_active_state() {
                    sel.clear();
                    return (event::Status::Ignored, EventStep::Cleared);
                }
                (event::Status::Ignored, EventStep::Other)
            }
        }
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            sel.modifiers = *modifiers;
            if sel.focused {
                match key.as_ref() {
                    keyboard::Key::Character("c" | "C") if modifiers.command() => {
                        if let Some(txt) = extract_selection_text(buffer, sel.selection) {
                            clipboard.write(clipboard::Kind::Standard, txt.clone());
                            clipboard.write(clipboard::Kind::Primary, txt);
                            return (event::Status::Captured, EventStep::Other);
                        }
                    }
                    keyboard::Key::Character("a" | "A") if modifiers.command() => {
                        select_all_buffer(buffer, sel, clipboard);
                        return (event::Status::Captured, EventStep::Other);
                    }
                    keyboard::Key::Named(key::Named::Escape) => {
                        if sel.context_menu.is_some() || sel.selection.is_some() {
                            sel.context_menu = None;
                            sel.selection = None;
                        }
                        return (event::Status::Ignored, EventStep::Cleared);
                    }
                    _ => {}
                }
            }
            (event::Status::Ignored, EventStep::Other)
        }
        _ => (event::Status::Ignored, EventStep::Other),
    }
}

struct ContextMenuOverlay<'a> {
    sel: &'a mut SelectionState,
    paragraph: &'a GraphicsParagraph,
    anchor_pos: Point,
}

impl<'a> ContextMenuOverlay<'a> {
    fn has_copy(&self) -> bool {
        extract_selection_text(self.paragraph.buffer(), self.sel.selection).is_some()
    }

    fn item_count(&self) -> usize {
        if self.has_copy() {
            2
        } else {
            1
        }
    }

    fn item_bounds(menu_bounds: Rectangle, idx: usize) -> Rectangle {
        Rectangle::new(
            Point::new(
                menu_bounds.x + CONTEXT_MENU_PAD_H,
                menu_bounds.y + CONTEXT_MENU_PAD_V + idx as f32 * CONTEXT_MENU_ITEM_HEIGHT,
            ),
            Size::new(
                (menu_bounds.width - CONTEXT_MENU_PAD_H * 2.0).max(1.0),
                CONTEXT_MENU_ITEM_HEIGHT,
            ),
        )
    }

    fn hovered_index(&self, menu_bounds: Rectangle, rel_pos: Point) -> Option<usize> {
        let count = self.item_count();
        for idx in 0..count {
            let local_rect = Rectangle::new(
                Point::new(
                    CONTEXT_MENU_PAD_H,
                    CONTEXT_MENU_PAD_V + idx as f32 * CONTEXT_MENU_ITEM_HEIGHT,
                ),
                Size::new(
                    (menu_bounds.width - CONTEXT_MENU_PAD_H * 2.0).max(1.0),
                    CONTEXT_MENU_ITEM_HEIGHT,
                ),
            );
            if local_rect.contains(rel_pos) {
                return Some(idx);
            }
        }
        None
    }
}

impl<'a, Message, Renderer> overlay::Overlay<Message, Theme, Renderer> for ContextMenuOverlay<'a>
where
    Renderer: text::Renderer<Font = Font, Paragraph = GraphicsParagraph>,
{
    fn layout(&mut self, _renderer: &Renderer, bounds: Size) -> layout::Node {
        let count = self.item_count() as f32;
        let menu_w = CONTEXT_MENU_WIDTH;
        let menu_h = CONTEXT_MENU_PAD_V * 2.0 + count * CONTEXT_MENU_ITEM_HEIGHT;
        let x = self.anchor_pos.x.clamp(0.0, (bounds.width - menu_w).max(0.0));
        let y = self.anchor_pos.y.clamp(0.0, (bounds.height - menu_h).max(0.0));
        layout::Node::new(Size::new(menu_w, menu_h)).move_to(Point::new(x, y))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        let ext = theme.extended_palette();

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    color: ext.background.strong.color,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 10.0,
                },
            },
            Background::Color(ext.background.weak.color),
        );

        let has_copy = self.has_copy();
        let hovered = self.sel.context_menu.and_then(|cm| cm.hovered_idx);
        let labels: &[&str] = if has_copy {
            &["Copy", "Select All"]
        } else {
            &["Select All"]
        };

        for (idx, label) in labels.iter().enumerate() {
            let item_bounds = Self::item_bounds(bounds, idx);
            if hovered == Some(idx) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: item_bounds,
                        border: Border {
                            radius: 4.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Background::Color(ext.primary.weak.color),
                );
            }
            renderer.fill_text(
                Text {
                    content: (*label).to_string(),
                    bounds: item_bounds.size(),
                    size: Pixels(13.0),
                    line_height: LineHeight::default(),
                    font: renderer.default_font(),
                    horizontal_alignment: alignment::Horizontal::Left,
                    vertical_alignment: alignment::Vertical::Center,
                    shaping: Shaping::Basic,
                    wrapping: Wrapping::None,
                },
                Point::new(item_bounds.x + 10.0, item_bounds.center_y()),
                ext.background.base.text,
                bounds,
            );
        }
    }

    fn on_event(
        &mut self,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
    ) -> event::Status {
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = cursor
                    .position_in(bounds)
                    .and_then(|rel| self.hovered_index(bounds, rel));
                if let Some(ref mut cm) = self.sel.context_menu {
                    cm.hovered_idx = hovered;
                }
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(rel) = cursor.position_in(bounds) {
                    if let Some(idx) = self.hovered_index(bounds, rel) {
                        let has_copy = self.has_copy();
                        if has_copy && idx == 0 {
                            if let Some(txt) =
                                extract_selection_text(self.paragraph.buffer(), self.sel.selection)
                            {
                                clipboard.write(clipboard::Kind::Standard, txt.clone());
                                clipboard.write(clipboard::Kind::Primary, txt);
                            }
                        } else {
                            select_all_buffer(self.paragraph.buffer(), self.sel, clipboard);
                        }
                    }
                    self.sel.context_menu = None;
                    event::Status::Captured
                } else {
                    self.sel.context_menu = None;
                    event::Status::Ignored
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if cursor.position_in(bounds).is_none() {
                    self.sel.context_menu = None;
                    event::Status::Ignored
                } else {
                    event::Status::Captured
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) => {
                self.sel.context_menu = None;
                event::Status::Captured
            }
            _ => event::Status::Ignored,
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

/// Plain text widget supporting click-drag, double/triple-click, Shift+Click,
/// `Ctrl+C`/`Ctrl+A`, Linux Primary selection, and right-click Copy/Select All.
#[allow(missing_debug_implementations)]
pub struct SelectableText<'a, Theme = iced::Theme, Renderer = iced::Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    fragment: text::Fragment<'a>,
    size: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    horizontal_alignment: alignment::Horizontal,
    vertical_alignment: alignment::Vertical,
    font: Option<Renderer::Font>,
    shaping: Shaping,
    wrapping: Wrapping,
    class: Theme::Class<'a>,
    selection_color: Option<Color>,
}

pub fn selectable_text<'a>(content: impl text::IntoFragment<'a>) -> SelectableText<'a> {
    SelectableText::new(content)
}

impl<'a, Theme, Renderer> SelectableText<'a, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    pub fn new(fragment: impl text::IntoFragment<'a>) -> Self {
        Self {
            fragment: fragment.into_fragment(),
            size: None,
            line_height: LineHeight::default(),
            width: Length::Shrink,
            height: Length::Shrink,
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            font: None,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::default(),
            class: Theme::default(),
            selection_color: None,
        }
    }

    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    pub fn font(mut self, font: impl Into<Renderer::Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn center(self) -> Self {
        self.align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center)
    }

    pub fn align_x(mut self, alignment: impl Into<alignment::Horizontal>) -> Self {
        self.horizontal_alignment = alignment.into();
        self
    }

    pub fn align_y(mut self, alignment: impl Into<alignment::Vertical>) -> Self {
        self.vertical_alignment = alignment.into();
        self
    }

    pub fn shaping(mut self, shaping: Shaping) -> Self {
        self.shaping = shaping;
        self
    }

    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    pub fn color(self, color: impl Into<Color>) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.color_maybe(Some(color))
    }

    pub fn color_maybe(self, color: Option<impl Into<Color>>) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        let color = color.map(Into::into);
        self.style(move |_theme| Style { color })
    }

    pub fn selection_color(mut self, color: impl Into<Color>) -> Self {
        self.selection_color = Some(color.into());
        self
    }
}

#[derive(Debug, Default)]
struct PlainState {
    content: String,
    paragraph: GraphicsParagraph,
    sel: SelectionState,
}

impl operation::Focusable for PlainState {
    fn is_focused(&self) -> bool {
        self.sel.focused
    }

    fn focus(&mut self) {
        self.sel.focused = true;
    }

    fn unfocus(&mut self) {
        self.sel.clear();
    }
}

impl<'a, Message, Renderer> Widget<Message, Theme, Renderer>
    for SelectableText<'a, Theme, Renderer>
where
    Renderer: text::Renderer<Font = Font, Paragraph = GraphicsParagraph>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PlainState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PlainState::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<PlainState>();

        layout::sized(limits, self.width, self.height, |limits| {
            let bounds = limits.max();
            let size = self.size.unwrap_or_else(|| renderer.default_size());
            let font = self.font.unwrap_or_else(|| renderer.default_font());

            let next_text = self.fragment.as_ref();
            if state.content != next_text {
                state.sel.clear();
                next_text.clone_into(&mut state.content);
                state.paragraph = GraphicsParagraph::with_text(Text {
                    content: next_text,
                    bounds,
                    size,
                    line_height: self.line_height,
                    font,
                    horizontal_alignment: self.horizontal_alignment,
                    vertical_alignment: self.vertical_alignment,
                    shaping: self.shaping,
                    wrapping: self.wrapping,
                });
            } else {
                match state.paragraph.compare(Text {
                    content: (),
                    bounds,
                    size,
                    line_height: self.line_height,
                    font,
                    horizontal_alignment: self.horizontal_alignment,
                    vertical_alignment: self.vertical_alignment,
                    shaping: self.shaping,
                    wrapping: self.wrapping,
                }) {
                    text::Difference::None => {}
                    text::Difference::Bounds => {
                        state.paragraph.resize(bounds);
                    }
                    text::Difference::Shape => {
                        state.paragraph = GraphicsParagraph::with_text(Text {
                            content: next_text,
                            bounds,
                            size,
                            line_height: self.line_height,
                            font,
                            horizontal_alignment: self.horizontal_alignment,
                            vertical_alignment: self.vertical_alignment,
                            shaping: self.shaping,
                            wrapping: self.wrapping,
                        });
                    }
                }
            }

            state.paragraph.min_bounds()
        })
    }

    fn operate(
        &self,
        tree: &mut Tree,
        _layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn operation::Operation,
    ) {
        let state = tree.state.downcast_mut::<PlainState>();
        operation.focusable(state, None);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) -> event::Status {
        let state = tree.state.downcast_mut::<PlainState>();
        let (status, _) = handle_selection_event(
            &mut state.sel,
            &state.paragraph,
            layout.bounds(),
            &event,
            cursor,
            clipboard,
        );
        status
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<PlainState>();
        if cursor.is_over(layout.bounds()) || state.sel.dragging {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<PlainState>();
        let style = theme.style(&self.class);
        let origin = paragraph_origin(layout.bounds(), &state.paragraph);
        let sel_color = self
            .selection_color
            .unwrap_or_else(|| default_selection_color(theme));

        draw_selection_quads(
            renderer,
            state.paragraph.buffer(),
            origin,
            state.sel.selection,
            viewport,
            sel_color,
        );

        iced::advanced::widget::text::draw(
            renderer,
            defaults,
            layout,
            &state.paragraph,
            style,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<PlainState>();
        let menu = state.sel.context_menu?;
        let anchor_pos = layout.position() + translation + Vector::new(menu.rel_pos.x, menu.rel_pos.y);
        Some(overlay::Element::new(Box::new(ContextMenuOverlay {
            sel: &mut state.sel,
            paragraph: &state.paragraph,
            anchor_pos,
        })))
    }
}

impl<'a, Message, Renderer> From<SelectableText<'a, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Renderer: text::Renderer<Font = Font, Paragraph = GraphicsParagraph> + 'a,
{
    fn from(widget: SelectableText<'a, Theme, Renderer>) -> Self {
        Element::new(widget)
    }
}

/// Rich formatted text widget supporting span links plus text selection,
/// drag-vs-click disambiguation, double/triple-click, `Ctrl+C`/`Ctrl+A`,
/// Primary clipboard, and right-click context menu.
#[allow(missing_debug_implementations)]
pub struct SelectableRich<'a, Link, Theme = iced::Theme, Renderer = iced::Renderer>
where
    Link: Clone + 'static,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    spans: Box<dyn AsRef<[Span<'a, Link, Renderer::Font>]> + 'a>,
    size: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    font: Option<Renderer::Font>,
    align_x: alignment::Horizontal,
    align_y: alignment::Vertical,
    wrapping: Wrapping,
    class: Theme::Class<'a>,
    selection_color: Option<Color>,
}

pub fn selectable_rich_text<'a, Link: Clone + 'static>(
    spans: impl AsRef<[Span<'a, Link, Font>]> + 'a,
) -> SelectableRich<'a, Link> {
    SelectableRich::with_spans(spans)
}

impl<'a, Link, Theme, Renderer> SelectableRich<'a, Link, Theme, Renderer>
where
    Link: Clone + 'static,
    Theme: Catalog,
    Renderer: text::Renderer,
    Renderer::Font: 'a,
{
    pub fn new() -> Self {
        Self {
            spans: Box::new([]),
            size: None,
            line_height: LineHeight::default(),
            width: Length::Shrink,
            height: Length::Shrink,
            font: None,
            align_x: alignment::Horizontal::Left,
            align_y: alignment::Vertical::Top,
            wrapping: Wrapping::default(),
            class: Theme::default(),
            selection_color: None,
        }
    }

    pub fn with_spans(spans: impl AsRef<[Span<'a, Link, Renderer::Font>]> + 'a) -> Self {
        Self {
            spans: Box::new(spans),
            ..Self::new()
        }
    }

    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    pub fn font(mut self, font: impl Into<Renderer::Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn center(self) -> Self {
        self.align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center)
    }

    pub fn align_x(mut self, alignment: impl Into<alignment::Horizontal>) -> Self {
        self.align_x = alignment.into();
        self
    }

    pub fn align_y(mut self, alignment: impl Into<alignment::Vertical>) -> Self {
        self.align_y = alignment.into();
        self
    }

    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    pub fn color(self, color: impl Into<Color>) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.color_maybe(Some(color))
    }

    pub fn color_maybe(self, color: Option<impl Into<Color>>) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        let color = color.map(Into::into);
        self.style(move |_theme| Style { color })
    }

    pub fn selection_color(mut self, color: impl Into<Color>) -> Self {
        self.selection_color = Some(color.into());
        self
    }
}

impl<'a, Link, Theme, Renderer> Default for SelectableRich<'a, Link, Theme, Renderer>
where
    Link: Clone + 'static,
    Theme: Catalog,
    Renderer: text::Renderer,
    Renderer::Font: 'a,
{
    fn default() -> Self {
        Self::new()
    }
}

struct RichState<Link> {
    spans: Vec<Span<'static, Link, Font>>,
    plain_text: String,
    pressed_span: Option<usize>,
    paragraph: GraphicsParagraph,
    sel: SelectionState,
}

impl<Link> operation::Focusable for RichState<Link> {
    fn is_focused(&self) -> bool {
        self.sel.focused
    }

    fn focus(&mut self) {
        self.sel.focused = true;
    }

    fn unfocus(&mut self) {
        self.sel.clear();
        self.pressed_span = None;
    }
}

fn spans_match_text<Link>(spans: &[Span<'_, Link, Font>], prev: &str) -> bool {
    let mut rem = prev;
    for s in spans {
        let piece = s.text.as_ref();
        let Some(rest) = rem.strip_prefix(piece) else {
            return false;
        };
        rem = rest;
    }
    rem.is_empty()
}

impl<'a, Link, Renderer> Widget<Link, Theme, Renderer>
    for SelectableRich<'a, Link, Theme, Renderer>
where
    Link: Clone + 'static,
    Renderer: text::Renderer<Font = Font, Paragraph = GraphicsParagraph>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<RichState<Link>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(RichState::<Link> {
            spans: Vec::new(),
            plain_text: String::new(),
            pressed_span: None,
            paragraph: GraphicsParagraph::default(),
            sel: SelectionState::default(),
        })
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<RichState<Link>>();
        let spans = self.spans.as_ref().as_ref();

        layout::sized(limits, self.width, self.height, |limits| {
            let bounds = limits.max();
            let size = self.size.unwrap_or_else(|| renderer.default_size());
            let font = self.font.unwrap_or_else(|| renderer.default_font());

            if !spans_match_text(spans, &state.plain_text) {
                state.plain_text.clear();
                for s in spans {
                    state.plain_text.push_str(s.text.as_ref());
                }
                state.sel.clear();
                state.pressed_span = None;
            }

            let text_with_spans = || Text {
                content: spans,
                bounds,
                size,
                line_height: self.line_height,
                font,
                horizontal_alignment: self.align_x,
                vertical_alignment: self.align_y,
                shaping: Shaping::Advanced,
                wrapping: self.wrapping,
            };

            if state.spans != spans {
                state.paragraph = GraphicsParagraph::with_spans(text_with_spans());
                state.spans = spans.iter().cloned().map(Span::to_static).collect();
            } else {
                match state.paragraph.compare(Text {
                    content: (),
                    bounds,
                    size,
                    line_height: self.line_height,
                    font,
                    horizontal_alignment: self.align_x,
                    vertical_alignment: self.align_y,
                    shaping: Shaping::Advanced,
                    wrapping: self.wrapping,
                }) {
                    text::Difference::None => {}
                    text::Difference::Bounds => {
                        state.paragraph.resize(bounds);
                    }
                    text::Difference::Shape => {
                        state.paragraph = GraphicsParagraph::with_spans(text_with_spans());
                    }
                }
            }

            state.paragraph.min_bounds()
        })
    }

    fn operate(
        &self,
        tree: &mut Tree,
        _layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn operation::Operation,
    ) {
        let state = tree.state.downcast_mut::<RichState<Link>>();
        operation.focusable(state, None);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Link>,
        _viewport: &Rectangle,
    ) -> event::Status {
        let state = tree.state.downcast_mut::<RichState<Link>>();
        let (status, step) = handle_selection_event(
            &mut state.sel,
            &state.paragraph,
            layout.bounds(),
            &event,
            cursor,
            clipboard,
        );

        match step {
            EventStep::SinglePressInside(local) => {
                state.pressed_span = state.paragraph.hit_span(local);
            }
            EventStep::DragActivated | EventStep::Cleared => {
                state.pressed_span = None;
            }
            EventStep::ClickReleased(local_opt) => {
                if let Some(pressed) = state.pressed_span.take() {
                    if let Some(local) = local_opt {
                        if state.paragraph.hit_span(local) == Some(pressed) {
                            if let Some(link) = self
                                .spans
                                .as_ref()
                                .as_ref()
                                .get(pressed)
                                .and_then(|s| s.link.clone())
                            {
                                shell.publish(link);
                            }
                        }
                    }
                }
            }
            EventStep::Other => {}
        }

        status
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<RichState<Link>>();
        if !state.sel.dragging {
            if cursor.position_in(layout.bounds()).is_some() {
                if let Some(abs_pos) = cursor.position() {
                    let origin = paragraph_origin(layout.bounds(), &state.paragraph);
                    let local = Point::new(abs_pos.x - origin.x, abs_pos.y - origin.y);
                    if let Some(span) = state
                        .paragraph
                        .hit_span(local)
                        .and_then(|idx| self.spans.as_ref().as_ref().get(idx))
                    {
                        if span.link.is_some() {
                            return mouse::Interaction::Pointer;
                        }
                    }
                }
            }
        }
        if cursor.is_over(layout.bounds()) || state.sel.dragging {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<RichState<Link>>();
        let style = theme.style(&self.class);
        let origin = paragraph_origin(layout.bounds(), &state.paragraph);
        let translation = origin - Point::ORIGIN;
        let spans = self.spans.as_ref().as_ref();

        let hovered_span = if !state.sel.dragging {
            cursor
                .position_in(layout.bounds())
                .and_then(|_| cursor.position())
                .and_then(|abs_pos| {
                    state
                        .paragraph
                        .hit_span(Point::new(abs_pos.x - origin.x, abs_pos.y - origin.y))
                })
        } else {
            None
        };

        // 1. Span highlight backgrounds (e.g. inline code chips).
        for (index, span) in spans.iter().enumerate() {
            if let Some(highlight) = span.highlight {
                let regions = state.paragraph.span_bounds(index);
                for bounds in &regions {
                    let bounds = Rectangle::new(
                        bounds.position() - Vector::new(span.padding.left, span.padding.top),
                        bounds.size()
                            + Size::new(span.padding.horizontal(), span.padding.vertical()),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: bounds + translation,
                            border: highlight.border,
                            ..Default::default()
                        },
                        highlight.background,
                    );
                }
            }
        }

        // 2. Active text selection highlights.
        let sel_color = self
            .selection_color
            .unwrap_or_else(|| default_selection_color(theme));
        draw_selection_quads(
            renderer,
            state.paragraph.buffer(),
            origin,
            state.sel.selection,
            viewport,
            sel_color,
        );

        // 3. Span underlines and strikethroughs.
        for (index, span) in spans.iter().enumerate() {
            let is_hovered_link = span.link.is_some() && Some(index) == hovered_span;
            if span.underline || span.strikethrough || is_hovered_link {
                let regions = state.paragraph.span_bounds(index);
                let size = span.size.or(self.size).unwrap_or(renderer.default_size());
                let line_height = span.line_height.unwrap_or(self.line_height).to_absolute(size);
                let color = span.color.or(style.color).unwrap_or(defaults.text_color);
                let baseline = translation
                    + Vector::new(0.0, size.0 + (line_height.0 - size.0) / 2.0);

                if span.underline || is_hovered_link {
                    for bounds in &regions {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    bounds.position() + baseline
                                        - Vector::new(0.0, size.0 * 0.08),
                                    Size::new(bounds.width, 1.0),
                                ),
                                ..Default::default()
                            },
                            color,
                        );
                    }
                }

                if span.strikethrough {
                    for bounds in &regions {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    bounds.position() + baseline - Vector::new(0.0, size.0 / 2.0),
                                    Size::new(bounds.width, 1.0),
                                ),
                                ..Default::default()
                            },
                            color,
                        );
                    }
                }
            }
        }

        // 4. Text glyphs.
        iced::advanced::widget::text::draw(
            renderer,
            defaults,
            layout,
            &state.paragraph,
            style,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Link, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<RichState<Link>>();
        let menu = state.sel.context_menu?;
        let anchor_pos = layout.position() + translation + Vector::new(menu.rel_pos.x, menu.rel_pos.y);
        Some(overlay::Element::new(Box::new(ContextMenuOverlay {
            sel: &mut state.sel,
            paragraph: &state.paragraph,
            anchor_pos,
        })))
    }
}

impl<'a, Link, Renderer> From<SelectableRich<'a, Link, Theme, Renderer>>
    for Element<'a, Link, Theme, Renderer>
where
    Link: Clone + 'static,
    Renderer: text::Renderer<Font = Font, Paragraph = GraphicsParagraph> + 'a,
{
    fn from(widget: SelectableRich<'a, Link, Theme, Renderer>) -> Self {
        Element::new(widget)
    }
}

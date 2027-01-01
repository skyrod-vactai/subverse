//! Desktop (`iced` 0.13) interactive Web Mercator OpenStreetMap tile compositor, custom-icon
//! marker layer, track polyline renderer, and Google Maps-style Place Card overlay.

use crate::selectable_text::selectable_text;
use crate::theme::{
    card_box, primary_button, subtle_button, txt as text, Palette, EMOJI_FONT,
};
use crate::ui_tree::{plus_stack_button, UiAction, UiRenderCtx};
use iced::alignment::{Horizontal, Vertical};
use iced::font::Weight as FontWeight;
use iced::mouse;
use iced::widget::canvas::{self, LineCap, LineJoin, Path, Stroke};
use iced::widget::{button, column, container, horizontal_space, image, row, stack, Canvas};
use iced::{Alignment, Border, Color, Element, Font, Length, Pixels, Point, Rectangle, Size};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use subverse_core::maps::{
    auto_fit_bounds_camera, clamp_mercator_lat, lat_lon_to_world_px, world_px_to_lat_lon,
    wrap_mercator_lon, MAX_MAP_ZOOM, TILE_SIZE_PX,
};
use subverse_core::ui_model::{
    MapRenderedTile, MapViewportQuery, UiKind, UiMapMarker, UiMapTrack, UiNode, UiTree,
};

const MIN_MAP_ZOOM: f64 = 1.0;

pub(crate) const MAX_MAP_CONVERGENCE_TICKS: u8 = 60;
pub(crate) static DESKTOP_MAP_CONVERGENCE_TICKS_LEFT: AtomicU8 = AtomicU8::new(0);
pub(crate) static DESKTOP_MAP_SAW_BLURRY_IN_VIEW: AtomicBool = AtomicBool::new(false);

pub(crate) fn arm_map_convergence() {
    DESKTOP_MAP_CONVERGENCE_TICKS_LEFT.store(MAX_MAP_CONVERGENCE_TICKS, Ordering::Relaxed);
    DESKTOP_MAP_SAW_BLURRY_IN_VIEW.store(true, Ordering::Relaxed);
}

pub(crate) fn begin_map_view_frame() {
    DESKTOP_MAP_SAW_BLURRY_IN_VIEW.store(false, Ordering::Relaxed);
}

#[derive(Debug, Clone)]
pub struct DesktopMapViewState {
    pub center_lat: f64,
    pub center_lon: f64,
    pub zoom: f64,
    pub selected_marker_id: Option<String>,
    pub width_px: u32,
    pub height_px: u32,
    pub last_marker_count: usize,
}

#[derive(Debug, Clone)]
pub enum MapUiAction {
    SetCamera {
        map_id: String,
        center_lat: f64,
        center_lon: f64,
        zoom: f64,
        width_px: u32,
        height_px: u32,
    },
    SelectMarker {
        map_id: String,
        marker_id: Option<String>,
    },
    CopyCoordinates(String),
}

struct TileHandleCaches {
    full_handles: VecDeque<((String, u8, u32, u32), image::Handle)>,
    rgba_images: VecDeque<((String, u8, u32, u32), ::image::RgbaImage)>,
    cropped_handles: VecDeque<((String, u8, u32, u32, u8), image::Handle)>,
}

impl Default for TileHandleCaches {
    fn default() -> Self {
        Self {
            full_handles: VecDeque::new(),
            rgba_images: VecDeque::new(),
            cropped_handles: VecDeque::new(),
        }
    }
}

static TILE_HANDLE_CACHE: OnceLock<Mutex<TileHandleCaches>> = OnceLock::new();

fn resolve_tile_image_handle(pub_key: &str, t: &MapRenderedTile) -> Option<image::Handle> {
    if t.png_bytes.is_empty() {
        return None;
    }
    let cache = TILE_HANDLE_CACHE.get_or_init(|| Mutex::new(TileHandleCaches::default()));
    if t.source_z == t.z {
        let key = (pub_key.to_string(), t.source_z, t.source_x, t.source_y);
        if let Ok(mut g) = cache.lock() {
            if let Some(pos) = g.full_handles.iter().position(|(k, _)| k == &key) {
                let entry = g.full_handles.remove(pos)?;
                let h = entry.1.clone();
                g.full_handles.push_back(entry);
                return Some(h);
            }
        }
        let handle = image::Handle::from_bytes(t.png_bytes.clone());
        if let Ok(mut g) = cache.lock() {
            g.full_handles.push_back((key, handle.clone()));
            while g.full_handles.len() > 256 {
                g.full_handles.pop_front();
            }
        }
        return Some(handle);
    }

    // Sub-quadrant crop of upscaled ancestor tile
    let crop_key = (pub_key.to_string(), t.z, t.x, t.y, t.source_z);
    if let Ok(mut g) = cache.lock() {
        if let Some(pos) = g.cropped_handles.iter().position(|(k, _)| k == &crop_key) {
            let entry = g.cropped_handles.remove(pos)?;
            let h = entry.1.clone();
            g.cropped_handles.push_back(entry);
            return Some(h);
        }
    }

    let src_key = (pub_key.to_string(), t.source_z, t.source_x, t.source_y);
    let rgba_opt = {
        let mut found = None;
        if let Ok(mut g) = cache.lock() {
            if let Some(pos) = g.rgba_images.iter().position(|(k, _)| k == &src_key) {
                let entry = g.rgba_images.remove(pos).unwrap();
                found = Some(entry.1.clone());
                g.rgba_images.push_back(entry);
            }
        }
        if found.is_some() {
            found
        } else {
            let decoded = ::image::load_from_memory(&t.png_bytes)
                .ok()
                .map(|img| img.to_rgba8());
            if let Some(ref img) = decoded {
                if let Ok(mut g) = cache.lock() {
                    g.rgba_images.push_back((src_key, img.clone()));
                    while g.rgba_images.len() > 96 {
                        g.rgba_images.pop_front();
                    }
                }
            }
            decoded
        }
    };
    let rgba = rgba_opt?;
    let bw = rgba.width();
    let bh = rgba.height();
    if bw == 0 || bh == 0 {
        return None;
    }
    let sx = ((t.uv_min_x * (bw as f32)).round() as u32).min(bw.saturating_sub(1));
    let sy = ((t.uv_min_y * (bh as f32)).round() as u32).min(bh.saturating_sub(1));
    let sw = (((t.uv_max_x - t.uv_min_x) * (bw as f32)).round() as u32)
        .clamp(1, bw.saturating_sub(sx));
    let sh = (((t.uv_max_y - t.uv_min_y) * (bh as f32)).round() as u32)
        .clamp(1, bh.saturating_sub(sy));
    let sub = ::image::imageops::crop_imm(&rgba, sx, sy, sw, sh).to_image();
    let handle = image::Handle::from_rgba(sw, sh, sub.into_raw());
    if let Ok(mut g) = cache.lock() {
        g.cropped_handles.push_back((crop_key, handle.clone()));
        while g.cropped_handles.len() > 256 {
            g.cropped_handles.pop_front();
        }
    }
    Some(handle)
}

fn wrapped_world_delta_x(wx: f64, cx: f64, world_px: f64) -> f64 {
    if world_px <= 0.0 {
        return wx - cx;
    }
    (wx - cx + world_px * 0.5).rem_euclid(world_px) - world_px * 0.5
}

fn parse_hex_color(hex: Option<&str>, fallback: Color) -> Color {
    let Some(raw) = hex.map(str::trim).and_then(|s| s.strip_prefix('#').or(Some(s))) else {
        return fallback;
    };
    if raw.len() == 6 {
        if let Ok(v) = u32::from_str_radix(raw, 16) {
            let r = ((v >> 16) & 0xFF) as f32 / 255.0;
            let g = ((v >> 8) & 0xFF) as f32 / 255.0;
            let b = (v & 0xFF) as f32 / 255.0;
            return Color::from_rgb(r, g, b);
        }
    }
    fallback
}

#[derive(Default)]
pub struct MapCanvasDragState {
    dragging: bool,
    drag_moved: bool,
    last_cursor: Option<Point>,
    last_click: Option<(Instant, Point)>,
}

struct MapCanvasProgram {
    map_id: String,
    pub_key: String,
    center_lat: f64,
    center_lon: f64,
    zoom: f64,
    selected_marker_id: Option<String>,
    tiles: Vec<MapRenderedTile>,
    markers: Vec<UiMapMarker>,
    tracks: Vec<UiMapTrack>,
    dark: bool,
}

impl MapCanvasProgram {
    fn marker_hit_test(&self, bounds: Rectangle, pos: Point) -> Option<String> {
        let w = bounds.width as f64;
        let h = bounds.height as f64;
        let world_px = TILE_SIZE_PX * 2.0_f64.powf(self.zoom);
        let (cx, cy) = lat_lon_to_world_px(self.center_lat, self.center_lon, self.zoom);
        let mut best: Option<(f64, String)> = None;
        for m in &self.markers {
            let (wx, wy) = lat_lon_to_world_px(m.lat, m.lon, self.zoom);
            let dx = wrapped_world_delta_x(wx, cx, world_px);
            let sx = w * 0.5 + dx;
            let sy = h * 0.5 + (wy - cy);
            let dist_sq = ((pos.x as f64) - sx).powi(2) + ((pos.y as f64) - sy).powi(2);
            if dist_sq <= 22.0 * 22.0 {
                if best.as_ref().is_none_or(|(d, _)| dist_sq < *d) {
                    best = Some((dist_sq, m.marker_id.clone()));
                }
            }
        }
        best.map(|(_, id)| id)
    }

    fn zoom_anchored_at(&self, bounds: Rectangle, cursor_pos: Point, new_z: f64) -> UiAction {
        let w = (bounds.width as f64).max(64.0);
        let h = (bounds.height as f64).max(64.0);
        let nz = new_z.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
        let (cx, cy) = lat_lon_to_world_px(self.center_lat, self.center_lon, self.zoom);
        let fx = cursor_pos.x as f64;
        let fy = cursor_pos.y as f64;
        let ax = cx + (fx - w * 0.5);
        let ay = cy + (fy - h * 0.5);
        let (alat, alon) = world_px_to_lat_lon(ax, ay, self.zoom);
        let (nax, nay) = lat_lon_to_world_px(alat, alon, nz);
        let ncx = nax - (fx - w * 0.5);
        let ncy = nay - (fy - h * 0.5);
        let (nlat, nlon) = world_px_to_lat_lon(ncx, ncy, nz);
        UiAction::Map(MapUiAction::SetCamera {
            map_id: self.map_id.clone(),
            center_lat: nlat,
            center_lon: nlon,
            zoom: nz,
            width_px: bounds.width.round().max(64.0) as u32,
            height_px: bounds.height.round().max(64.0) as u32,
        })
    }
}

impl canvas::Program<UiAction> for MapCanvasProgram {
    type State = MapCanvasDragState;

    fn update(
        &self,
        state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<UiAction>) {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    state.dragging = true;
                    state.drag_moved = false;
                    state.last_cursor = Some(pos);
                    return (canvas::event::Status::Captured, None);
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if state.dragging {
                    let pos_opt = cursor
                        .position_in(bounds)
                        .or_else(|| cursor.position().map(|p| Point::new(p.x - bounds.x, p.y - bounds.y)));
                    if let (Some(prev), Some(cur)) = (state.last_cursor, pos_opt) {
                        let dx = (cur.x - prev.x) as f64;
                        let dy = (cur.y - prev.y) as f64;
                        if dx.abs() > 1.5 || dy.abs() > 1.5 {
                            state.drag_moved = true;
                            state.last_cursor = Some(cur);
                            let (cx, cy) =
                                lat_lon_to_world_px(self.center_lat, self.center_lon, self.zoom);
                            let (nlat, nlon) =
                                world_px_to_lat_lon(cx - dx, cy - dy, self.zoom);
                            return (
                                canvas::event::Status::Captured,
                                Some(UiAction::Map(MapUiAction::SetCamera {
                                    map_id: self.map_id.clone(),
                                    center_lat: nlat,
                                    center_lon: nlon,
                                    zoom: self.zoom,
                                    width_px: bounds.width.round().max(64.0) as u32,
                                    height_px: bounds.height.round().max(64.0) as u32,
                                })),
                            );
                        }
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    let was_drag = state.drag_moved;
                    state.drag_moved = false;
                    if !was_drag {
                        if let Some(pos) = cursor.position_in(bounds).or(state.last_cursor) {
                            if let Some(hit_id) = self.marker_hit_test(bounds, pos) {
                                state.last_click = None;
                                return (
                                    canvas::event::Status::Captured,
                                    Some(UiAction::Map(MapUiAction::SelectMarker {
                                        map_id: self.map_id.clone(),
                                        marker_id: Some(hit_id),
                                    })),
                                );
                            }
                            let now = Instant::now();
                            if let Some((prev_t, prev_p)) = state.last_click {
                                let dt = now.duration_since(prev_t).as_millis();
                                let dist = ((pos.x - prev_p.x).powi(2) + (pos.y - prev_p.y).powi(2)).sqrt();
                                if dt <= 360 && dist <= 18.0 {
                                    state.last_click = None;
                                    return (
                                        canvas::event::Status::Captured,
                                        Some(self.zoom_anchored_at(bounds, pos, self.zoom + 1.0)),
                                    );
                                }
                            }
                            state.last_click = Some((now, pos));
                            if self.selected_marker_id.is_some() {
                                return (
                                    canvas::event::Status::Captured,
                                    Some(UiAction::Map(MapUiAction::SelectMarker {
                                        map_id: self.map_id.clone(),
                                        marker_id: None,
                                    })),
                                );
                            }
                        }
                    }
                    return (canvas::event::Status::Captured, None);
                }
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y as f64 * 0.5,
                        mouse::ScrollDelta::Pixels { y, .. } => (y as f64) / 120.0,
                    };
                    if dy.abs() > 1e-4 {
                        let nz = (self.zoom + dy).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
                        return (
                            canvas::event::Status::Captured,
                            Some(self.zoom_anchored_at(bounds, pos, nz)),
                        );
                    }
                }
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            mouse::Interaction::Grabbing
        } else if let Some(pos) = cursor.position_in(bounds) {
            if self.marker_hit_test(bounds, pos).is_some() {
                mouse::Interaction::Pointer
            } else {
                mouse::Interaction::Grab
            }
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
        let w = bounds.width as f64;
        let h = bounds.height as f64;
        if w <= 1.0 || h <= 1.0 {
            return vec![frame.into_geometry()];
        }

        // Ocean backdrop + subtle grid while tiles sync
        frame.fill_rectangle(
            Point::ORIGIN,
            bounds.size(),
            Color::from_rgb(0.10, 0.15, 0.20),
        );
        let target_z = (self.zoom.round() as i32).clamp(0, MAX_MAP_ZOOM as i32) as u8;
        let scale = 2.0_f64.powf(self.zoom - (target_z as f64));
        let tile_draw = TILE_SIZE_PX * scale;
        let world_z_px = TILE_SIZE_PX * ((1u32 << target_z) as f64);
        let (cx_z, cy_z) = lat_lon_to_world_px(self.center_lat, self.center_lon, target_z as f64);

        let grid_stroke = Stroke::default()
            .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))
            .with_width(1.0);
        let step = (tile_draw as f32).max(32.0);
        let mut gx = ((w * 0.5 - (cx_z % TILE_SIZE_PX) * scale) as f32).rem_euclid(step);
        while gx < bounds.width {
            frame.stroke(
                &Path::line(Point::new(gx, 0.0), Point::new(gx, bounds.height)),
                grid_stroke,
            );
            gx += step;
        }
        let mut gy = ((h * 0.5 - (cy_z % TILE_SIZE_PX) * scale) as f32).rem_euclid(step);
        while gy < bounds.height {
            frame.stroke(
                &Path::line(Point::new(0.0, gy), Point::new(bounds.width, gy)),
                grid_stroke,
            );
            gy += step;
        }

        // 1. Raster OpenStreetMap tiles (exact or upscaled ancestor crop)
        for t in &self.tiles {
            if t.z != target_z {
                continue;
            }
            let Some(handle) = resolve_tile_image_handle(&self.pub_key, t) else {
                continue;
            };
            let tx_z = (t.x as f64) * TILE_SIZE_PX;
            let ty_z = (t.y as f64) * TILE_SIZE_PX;
            let dcx = wrapped_world_delta_x(tx_z + 128.0, cx_z, world_z_px);
            let dst_x = (w * 0.5 + (dcx - 128.0) * scale).floor() as f32;
            let dst_y = (h * 0.5 + (ty_z - cy_z) * scale).floor() as f32;
            let dim = (tile_draw.ceil() + 0.5) as f32;
            frame.draw_image(
                Rectangle {
                    x: dst_x,
                    y: dst_y,
                    width: dim,
                    height: dim,
                },
                &handle,
            );
        }

        // 2. Track polylines
        let world_cont_px = TILE_SIZE_PX * 2.0_f64.powf(self.zoom);
        let (cx_cont, cy_cont) = lat_lon_to_world_px(self.center_lat, self.center_lon, self.zoom);
        for track in &self.tracks {
            if track.points.len() < 2 {
                continue;
            }
            let line_color = parse_hex_color(track.color_hex.as_deref(), p.accent);
            let path = Path::new(|b| {
                let mut prev_sx: Option<f32> = None;
                for pt in &track.points {
                    let (wx, wy) = lat_lon_to_world_px(pt.lat, pt.lon, self.zoom);
                    let dx = wrapped_world_delta_x(wx, cx_cont, world_cont_px);
                    let sx = (w * 0.5 + dx) as f32;
                    let sy = (h * 0.5 + (wy - cy_cont)) as f32;
                    if prev_sx.is_none_or(|psx| (sx - psx).abs() > bounds.width * 0.75) {
                        b.move_to(Point::new(sx, sy));
                    } else {
                        b.line_to(Point::new(sx, sy));
                    }
                    prev_sx = Some(sx);
                }
            });
            frame.stroke(
                &path,
                Stroke::default()
                    .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.4))
                    .with_width(5.5)
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round),
            );
            frame.stroke(
                &path,
                Stroke::default()
                    .with_color(line_color)
                    .with_width(3.2)
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round),
            );
        }

        // 3. Custom-icon markers
        for marker in &self.markers {
            let (wx, wy) = lat_lon_to_world_px(marker.lat, marker.lon, self.zoom);
            let dx = wrapped_world_delta_x(wx, cx_cont, world_cont_px);
            let sx = (w * 0.5 + dx) as f32;
            let sy = (h * 0.5 + (wy - cy_cont)) as f32;
            if sx < -40.0 || sx > bounds.width + 40.0 || sy < -40.0 || sy > bounds.height + 40.0 {
                continue;
            }
            let is_sel = self
                .selected_marker_id
                .as_deref()
                .is_some_and(|id| id == marker.marker_id);
            let pin_tint = parse_hex_color(marker.color_hex.as_deref(), p.accent);
            let radius = if is_sel { 18.0 } else { 15.0 };

            // Drop shadow + circular badge
            frame.fill(
                &Path::circle(Point::new(sx, sy + 2.0), radius + 1.0),
                Color::from_rgba(0.0, 0.0, 0.0, 0.32),
            );
            frame.fill(
                &Path::circle(Point::new(sx, sy), radius),
                if is_sel { pin_tint } else { p.bg_card },
            );
            frame.stroke(
                &Path::circle(Point::new(sx, sy), radius),
                Stroke::default()
                    .with_color(if is_sel { Color::WHITE } else { pin_tint })
                    .with_width(if is_sel { 2.5 } else { 1.8 }),
            );
            let glyph = if marker.icon.trim().is_empty() {
                "📍"
            } else {
                marker.icon.as_str()
            };
            frame.fill_text(canvas::Text {
                content: glyph.to_string(),
                position: Point::new(sx, sy),
                color: p.text_primary,
                size: Pixels(if is_sel { 16.0 } else { 14.0 }),
                font: EMOJI_FONT,
                horizontal_alignment: Horizontal::Center,
                vertical_alignment: Vertical::Center,
                ..canvas::Text::default()
            });

            if is_sel || self.zoom >= 11.5 || self.markers.len() <= 8 {
                let lbl: String = marker.title.chars().take(20).collect();
                if !lbl.is_empty() {
                    let pill_w = ((lbl.chars().count() as f32) * 6.8 + 12.0).clamp(36.0, 148.0);
                    let pill_x = sx - pill_w * 0.5;
                    let pill_y = sy + radius + 3.0;
                    let pill_bg = Path::new(|b| {
                        b.rounded_rectangle(
                            Point::new(pill_x, pill_y),
                            Size::new(pill_w, 17.0),
                            5.0.into(),
                        );
                    });
                    frame.fill(
                        &pill_bg,
                        Color {
                            a: 0.90,
                            ..p.bg_card
                        },
                    );
                    frame.fill_text(canvas::Text {
                        content: lbl,
                        position: Point::new(sx, pill_y + 8.5),
                        color: p.text_primary,
                        size: Pixels(10.5),
                        font: Font {
                            weight: if is_sel {
                                FontWeight::Bold
                            } else {
                                FontWeight::Medium
                            },
                            ..Font::DEFAULT
                        },
                        horizontal_alignment: Horizontal::Center,
                        vertical_alignment: Vertical::Center,
                        ..canvas::Text::default()
                    });
                }
            }
        }

        vec![frame.into_geometry()]
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_map_card<'a>(
    tree: &'a UiTree,
    node: &'a UiNode,
    map_id: &'a str,
    title: &'a str,
    initial_center_lat: f64,
    initial_center_lon: f64,
    initial_zoom: f64,
    tile_publisher: &'a Option<String>,
    tile_root_stream_id: &'a Option<String>,
    markers: &'a [UiMapMarker],
    tracks: &'a [UiMapTrack],
    ctx: &UiRenderCtx<'a>,
    show_actions: bool,
) -> Element<'a, UiAction> {
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);
    let highlighted = node.on_stack || node.sealed_in_tos_stream;

    let (center_lat, center_lon, zoom, selected_marker_id, width_px, height_px) =
        if let Some(st) = ctx.map_states.get(map_id) {
            if st.last_marker_count == 0 && !markers.is_empty() {
                (
                    initial_center_lat,
                    initial_center_lon,
                    initial_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64),
                    st.selected_marker_id.clone(),
                    st.width_px.max(560),
                    st.height_px.max(320),
                )
            } else {
                (
                    st.center_lat,
                    st.center_lon,
                    st.zoom,
                    st.selected_marker_id.clone(),
                    st.width_px.max(560),
                    st.height_px.max(320),
                )
            }
        } else {
            (
                initial_center_lat,
                initial_center_lon,
                initial_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64),
                None,
                640,
                320,
            )
        };

    let tiles = ctx.node.map_viewport_tiles(MapViewportQuery {
        map_id: map_id.to_string(),
        center_lat,
        center_lon,
        zoom,
        width_px,
        height_px,
        tile_publisher: tile_publisher.clone(),
        tile_root_stream_id: tile_root_stream_id.clone(),
    });
    let target_z_u8 = (zoom.round() as i32).clamp(0, MAX_MAP_ZOOM as i32) as u8;
    if tiles.is_empty() || tiles.iter().any(|t| t.source_z < target_z_u8) {
        DESKTOP_MAP_SAW_BLURRY_IN_VIEW.store(true, Ordering::Relaxed);
    }

    // Header bar
    let mut summary_parts = Vec::new();
    if !markers.is_empty() {
        summary_parts.push(format!(
            "{} {}",
            markers.len(),
            if markers.len() == 1 { "place" } else { "places" }
        ));
    }
    if !tracks.is_empty() {
        summary_parts.push(format!(
            "{} {}",
            tracks.len(),
            if tracks.len() == 1 { "track" } else { "tracks" }
        ));
    }
    summary_parts.push(format!("z{}", zoom.round() as i32));
    let meta_str = summary_parts.join(" · ");

    let mut header = row![
        text("🗺️").size(16).font(EMOJI_FONT),
        selectable_text(if title.trim().is_empty() { "Map" } else { title })
            .size(14)
            .font(Font {
                weight: FontWeight::Bold,
                ..Font::DEFAULT
            })
            .color(p.text_primary),
        text(meta_str).size(11).color(p.text_muted),
        horizontal_space(),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if show_actions {
        if let Some(ref h) = node.item_handle {
            header = header.push(plus_stack_button(
                h,
                node.on_stack,
                node.sealed_in_tos_stream,
                dark,
            ));
        }
    }

    let program = MapCanvasProgram {
        map_id: map_id.to_string(),
        pub_key: tile_publisher.clone().unwrap_or_default(),
        center_lat,
        center_lon,
        zoom,
        selected_marker_id: selected_marker_id.clone(),
        tiles: tiles.clone(),
        markers: markers.to_vec(),
        tracks: tracks.to_vec(),
        dark,
    };

    let vp_height = if show_actions { 320.0 } else { 240.0 };
    let map_canvas: Element<'a, UiAction> = Canvas::new(program)
        .width(Length::Fill)
        .height(Length::Fixed(vp_height))
        .into();

    // Floating zoom / fit controls
    let zoom_in_z = (zoom.floor() + 1.0).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
    let zoom_out_z = (zoom.ceil() - 1.0).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
    let mut ctrl_col = column![
        button(text("+").size(14))
            .padding([3, 9])
            .style(subtle_button(dark, true, 6.0))
            .on_press(UiAction::Map(MapUiAction::SetCamera {
                map_id: map_id.to_string(),
                center_lat,
                center_lon,
                zoom: zoom_in_z,
                width_px,
                height_px,
            })),
        button(text("−").size(14))
            .padding([3, 9])
            .style(subtle_button(dark, true, 6.0))
            .on_press(UiAction::Map(MapUiAction::SetCamera {
                map_id: map_id.to_string(),
                center_lat,
                center_lon,
                zoom: zoom_out_z,
                width_px,
                height_px,
            })),
    ]
    .spacing(4);

    if !markers.is_empty() || !tracks.is_empty() {
        let mut all_pts: Vec<(f64, f64)> = markers.iter().map(|m| (m.lat, m.lon)).collect();
        for tr in tracks {
            for pt in &tr.points {
                all_pts.push((pt.lat, pt.lon));
            }
        }
        let (flat, flon, fz) = auto_fit_bounds_camera(&all_pts, width_px as f64, height_px as f64);
        ctrl_col = ctrl_col.push(
            button(text("⊡").size(13))
                .padding([3, 8])
                .style(subtle_button(dark, true, 6.0))
                .on_press(UiAction::Map(MapUiAction::SetCamera {
                    map_id: map_id.to_string(),
                    center_lat: flat,
                    center_lon: flon,
                    zoom: fz,
                    width_px,
                    height_px,
                })),
        );
    }

    let selected_marker = selected_marker_id
        .as_deref()
        .and_then(|sel| markers.iter().find(|m| m.marker_id == sel));

    let attrib_text = if tiles.is_empty() {
        "Syncing tiles… · © OpenStreetMap"
    } else {
        "© OpenStreetMap"
    };

    let overlay_bottom: Element<'a, UiAction> = if let Some(m) = selected_marker {
        render_place_card_overlay(
            tree,
            map_id,
            m,
            zoom,
            width_px,
            height_px,
            dark,
        )
    } else {
        row![
            horizontal_space(),
            container(text(attrib_text).size(10).color(p.text_muted))
                .padding([2, 6])
                .style(move |_t: &iced::Theme| container::Style {
                    background: Some(
                        Color {
                            a: 0.84,
                            ..p.bg_card
                        }
                        .into(),
                    ),
                    border: Border {
                        color: p.border_subtle,
                        width: 0.5,
                        radius: 5.0.into(),
                    },
                    ..Default::default()
                }),
        ]
        .width(Length::Fill)
        .into()
    };

    let hud_overlay = column![
        row![horizontal_space(), ctrl_col].width(Length::Fill),
        iced::widget::vertical_space(),
        overlay_bottom,
    ]
    .padding(8)
    .width(Length::Fill)
    .height(Length::Fixed(vp_height));

    let viewport = container(stack![map_canvas, hud_overlay])
        .width(Length::Fill)
        .height(Length::Fixed(vp_height))
        .clip(true)
        .style(move |_t: &iced::Theme| container::Style {
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        });

    if !show_actions {
        return viewport.into();
    }

    let card_body = column![header, viewport].spacing(8).width(Length::Fill);

    container(card_body)
        .padding(10)
        .width(Length::Fill)
        .style(card_box(dark, highlighted, 10.0))
        .into()
}

fn render_place_card_overlay<'a>(
    tree: &'a UiTree,
    map_id: &str,
    marker: &'a UiMapMarker,
    current_zoom: f64,
    width_px: u32,
    height_px: u32,
    dark: bool,
) -> Element<'a, UiAction> {
    let p = Palette::for_theme(dark);
    let coord_str = format!("{:.5}, {:.5}", marker.lat, marker.lon);
    let doc_info = marker
        .doc_node
        .and_then(|idx| tree.nodes.get(idx as usize))
        .and_then(|dn| match &dn.kind {
            UiKind::Document { doc_id, .. } => Some((dn.item_handle.clone(), doc_id.clone())),
            _ => None,
        });

    let mut top_row = row![
        text(if marker.icon.trim().is_empty() {
            "📍"
        } else {
            marker.icon.as_str()
        })
        .size(19)
        .font(EMOJI_FONT),
        column![
            selectable_text(marker.title.as_str())
                .size(13)
                .font(Font {
                    weight: FontWeight::Bold,
                    ..Font::DEFAULT
                })
                .color(p.text_primary),
            selectable_text(if marker.subtitle.is_empty() {
                coord_str.clone()
            } else {
                marker.subtitle.clone()
            })
            .size(11)
            .color(p.text_muted),
        ]
        .spacing(1),
        horizontal_space(),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if let Some(ref h) = marker.item_handle {
        top_row = top_row.push(plus_stack_button(h, false, false, dark));
    }
    top_row = top_row.push(
        button(text("✕").size(11))
            .padding([2, 7])
            .style(subtle_button(dark, false, 6.0))
            .on_press(UiAction::Map(MapUiAction::SelectMarker {
                map_id: map_id.to_string(),
                marker_id: None,
            })),
    );

    let mut place_col = column![top_row].spacing(5).width(Length::Fill);

    let clean_preview: String = marker
        .summary_markdown
        .replace("**", "")
        .replace('`', "")
        .lines()
        .filter(|l| !l.trim().starts_with("[Read linked article]"))
        .map(|l| l.trim().trim_start_matches("- "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if !clean_preview.is_empty() {
        let short: String = clean_preview.chars().take(150).collect();
        place_col = place_col.push(selectable_text(short).size(11.5).color(p.text_primary));
    }

    let mut action_row = row![
        button(
            text(coord_str.clone())
                .size(10.5)
                .font(Font::MONOSPACE)
                .color(p.accent),
        )
        .padding([2, 6])
        .style(subtle_button(dark, false, 5.0))
        .on_press(UiAction::Map(MapUiAction::CopyCoordinates(coord_str))),
        button(text("Center").size(10.5))
            .padding([2, 7])
            .style(subtle_button(dark, true, 5.0))
            .on_press(UiAction::Map(MapUiAction::SetCamera {
                map_id: map_id.to_string(),
                center_lat: clamp_mercator_lat(marker.lat),
                center_lon: wrap_mercator_lon(marker.lon),
                zoom: current_zoom.max(14.0),
                width_px,
                height_px,
            })),
        horizontal_space(),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if let Some(ref cit) = marker.citation_target {
        if !cit.trim().is_empty() {
            action_row = action_row.push(
                button(text("🔗 Article").size(11))
                    .padding([3, 9])
                    .style(subtle_button(dark, true, 6.0))
                    .on_press(UiAction::OpenCitation {
                        target_id: cit.clone(),
                        item_handle: marker.item_handle.clone(),
                    }),
            );
        }
    }
    if let Some((doc_handle, doc_id)) = doc_info {
        action_row = action_row.push(
            button(text("📖 Details").size(11))
                .padding([3, 9])
                .style(primary_button(dark, 6.0))
                .on_press(UiAction::OpenDocumentReader {
                    item_handle: doc_handle,
                    doc_id,
                }),
        );
    }
    place_col = place_col.push(action_row);

    container(place_col)
        .padding(10)
        .width(Length::Fill)
        .style(move |_t: &iced::Theme| container::Style {
            background: Some(
                Color {
                    a: 0.96,
                    ..p.bg_card
                }
                .into(),
            ),
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        })
        .into()
}

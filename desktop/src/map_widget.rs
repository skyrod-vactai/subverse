//! Desktop (`iced` 0.13) interactive Web Mercator OpenStreetMap tile compositor, custom-icon
//! marker layer, track polyline renderer, and Google Maps-style Place Card overlay.

use crate::selectable_text::selectable_text;
use crate::theme::{
    card_box, chip_box, primary_button, subtle_button, txt as text, with_tooltip, Palette,
    EMOJI_FONT,
};
use crate::ui_tree::{plus_stack_button, UiAction, UiRenderCtx};
use iced::advanced::graphics::geometry;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::event::{self, Event};
use iced::font::Weight as FontWeight;
use iced::mouse;
use iced::widget::canvas::{self, LineCap, LineJoin, Path, Stroke};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, image, opaque, row, stack,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Pixels, Point, Rectangle, Shadow,
    Size, Theme, Vector,
};
use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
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
const STANDALONE_MAP_HEIGHT: f32 = 320.0;
const EMBEDDED_MAP_HEIGHT: f32 = 250.0;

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
    pub user_moved_camera: bool,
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
    FitBounds {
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
    ToggleExpand {
        map_id: Option<String>,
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
static MEASURED_VIEWPORT_SIZES: OnceLock<Mutex<HashMap<(String, bool), (u32, u32)>>> =
    OnceLock::new();

fn record_measured_map_size(map_id: &str, is_fullscreen: bool, size: Size) {
    if map_id.is_empty() || size.width < 64.0 || size.height < 64.0 {
        return;
    }
    let w = size.width.round() as u32;
    let h = size.height.round() as u32;
    let store = MEASURED_VIEWPORT_SIZES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = store.lock() {
        if g.len() > 256 {
            g.clear();
        }
        g.insert((map_id.to_string(), is_fullscreen), (w, h));
    }
}

fn lookup_measured_map_size(map_id: &str, is_fullscreen: bool) -> Option<(u32, u32)> {
    let store = MEASURED_VIEWPORT_SIZES.get()?;
    store
        .lock()
        .ok()
        .and_then(|g| g.get(&(map_id.to_string(), is_fullscreen)).copied())
}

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
            while g.full_handles.len() > 384 {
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
        while g.cropped_handles.len() > 384 {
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
    let Some(raw) = hex
        .map(str::trim)
        .and_then(|s| s.strip_prefix('#').or(Some(s)))
    else {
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

fn map_hud_button_style(dark: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let p = Palette::for_theme(dark);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if hovered {
            Color {
                a: 0.98,
                ..p.bg_chip
            }
        } else {
            Color {
                a: 0.94,
                ..p.bg_card
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if hovered { p.accent } else { p.text_primary },
            border: Border {
                color: if hovered { p.accent } else { p.border_subtle },
                width: 1.0,
                radius: 7.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if dark { 0.36 } else { 0.16 }),
                offset: Vector::new(0.0, 1.5),
                blur_radius: 4.0,
            },
        }
    }
}

fn map_hud_icon_button<'a>(
    glyph: &'a str,
    tooltip: &'a str,
    action: UiAction,
    dark: bool,
) -> Element<'a, UiAction> {
    let btn = button(
        container(text(glyph).size(14))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .padding(0)
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .style(map_hud_button_style(dark))
    .on_press(action);
    with_tooltip(btn, tooltip, dark)
}

#[derive(Default)]
pub struct MapCanvasDragState {
    dragging: bool,
    drag_moved: bool,
    last_cursor: Option<Point>,
    last_click: Option<(Instant, Point)>,
}

#[derive(Clone)]
pub(crate) struct MapCanvasProgram {
    pub(crate) map_id: String,
    pub(crate) pub_key: String,
    pub(crate) center_lat: f64,
    pub(crate) center_lon: f64,
    pub(crate) zoom: f64,
    pub(crate) selected_marker_id: Option<String>,
    pub(crate) tiles: Vec<MapRenderedTile>,
    pub(crate) markers: Vec<UiMapMarker>,
    pub(crate) tracks: Vec<UiMapTrack>,
    pub(crate) dark: bool,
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
            if dist_sq <= 22.0 * 22.0
                && best.as_ref().is_none_or(|(d, _)| dist_sq < *d)
            {
                best = Some((dist_sq, m.marker_id.clone()));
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

    fn handle_mouse_event(
        &self,
        state: &mut MapCanvasDragState,
        mouse_event: mouse::Event,
        bounds: Rectangle,
        visible_bounds: Option<Rectangle>,
        cursor: mouse::Cursor,
    ) -> (event::Status, Option<UiAction>) {
        let cursor_in_visible = visible_bounds.is_some_and(|vb| cursor.is_over(vb));
        match mouse_event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                if cursor_in_visible {
                    if let Some(pos) = cursor.position_in(bounds) {
                        state.dragging = true;
                        state.drag_moved = false;
                        state.last_cursor = Some(pos);
                        return (event::Status::Captured, None);
                    }
                }
            }
            mouse::Event::CursorMoved { .. } => {
                if state.dragging {
                    let pos_opt = cursor.position_in(bounds).or_else(|| {
                        cursor
                            .position()
                            .map(|p| Point::new(p.x - bounds.x, p.y - bounds.y))
                    });
                    if let (Some(prev), Some(cur)) = (state.last_cursor, pos_opt) {
                        let dx = (cur.x - prev.x) as f64;
                        let dy = (cur.y - prev.y) as f64;
                        if dx.abs() > 1.5 || dy.abs() > 1.5 {
                            state.drag_moved = true;
                            state.last_cursor = Some(cur);
                            let (cx, cy) =
                                lat_lon_to_world_px(self.center_lat, self.center_lon, self.zoom);
                            let (nlat, nlon) = world_px_to_lat_lon(cx - dx, cy - dy, self.zoom);
                            return (
                                event::Status::Captured,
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
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if state.dragging {
                    state.dragging = false;
                    let was_drag = state.drag_moved;
                    state.drag_moved = false;
                    if !was_drag {
                        if let Some(pos) = cursor.position_in(bounds).or(state.last_cursor) {
                            if let Some(hit_id) = self.marker_hit_test(bounds, pos) {
                                state.last_click = None;
                                return (
                                    event::Status::Captured,
                                    Some(UiAction::Map(MapUiAction::SelectMarker {
                                        map_id: self.map_id.clone(),
                                        marker_id: Some(hit_id),
                                    })),
                                );
                            }
                            let now = Instant::now();
                            if let Some((prev_t, prev_p)) = state.last_click {
                                let dt = now.duration_since(prev_t).as_millis();
                                let dist =
                                    ((pos.x - prev_p.x).powi(2) + (pos.y - prev_p.y).powi(2))
                                        .sqrt();
                                if dt <= 360 && dist <= 18.0 {
                                    state.last_click = None;
                                    return (
                                        event::Status::Captured,
                                        Some(self.zoom_anchored_at(bounds, pos, self.zoom + 1.0)),
                                    );
                                }
                            }
                            state.last_click = Some((now, pos));
                            if self.selected_marker_id.is_some() {
                                return (
                                    event::Status::Captured,
                                    Some(UiAction::Map(MapUiAction::SelectMarker {
                                        map_id: self.map_id.clone(),
                                        marker_id: None,
                                    })),
                                );
                            }
                        }
                    }
                    return (event::Status::Captured, None);
                }
            }
            mouse::Event::WheelScrolled { delta } => {
                if cursor_in_visible {
                    if let Some(pos) = cursor.position_in(bounds) {
                        let dy = match delta {
                            mouse::ScrollDelta::Lines { y, .. } => y as f64 * 0.5,
                            mouse::ScrollDelta::Pixels { y, .. } => (y as f64) / 120.0,
                        };
                        if dy.abs() > 1e-4 {
                            let nz = (self.zoom + dy).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
                            return (
                                event::Status::Captured,
                                Some(self.zoom_anchored_at(bounds, pos, nz)),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        (event::Status::Ignored, None)
    }

    /// Builds two separate [`geometry::Renderer::Geometry`] passes:
    /// 1. `tiles_frame`: ocean backdrop + grid + raster OpenStreetMap tiles.
    /// 2. `vectors_frame`: track polylines + custom-icon markers + labels (no images).
    ///
    /// Keeping vector polylines and marker circles in their own `renderer.with_layer(...)` pass
    /// strictly above `tiles_frame` is essential in `iced` 0.13 because both `iced_wgpu` and
    /// `iced_tiny_skia` render `layer.images` *after* `layer.triangles`/`layer.primitives`
    /// within any single render layer.
    pub(crate) fn draw_layers<R: geometry::Renderer>(
        &self,
        renderer: &R,
        bounds: Rectangle,
    ) -> (R::Geometry, R::Geometry) {
        let p = Palette::for_theme(self.dark);
        let mut tiles_frame = canvas::Frame::<R>::new(renderer, bounds.size());
        let mut vectors_frame = canvas::Frame::<R>::new(renderer, bounds.size());
        let w = bounds.width as f64;
        let h = bounds.height as f64;
        if w <= 1.0 || h <= 1.0 {
            return (tiles_frame.into_geometry(), vectors_frame.into_geometry());
        }

        // Layer 1: Ocean backdrop + subtle tile grid + raster OpenStreetMap tiles
        tiles_frame.fill_rectangle(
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
            tiles_frame.stroke(
                &Path::line(Point::new(gx, 0.0), Point::new(gx, bounds.height)),
                grid_stroke,
            );
            gx += step;
        }
        let mut gy = ((h * 0.5 - (cy_z % TILE_SIZE_PX) * scale) as f32).rem_euclid(step);
        while gy < bounds.height {
            tiles_frame.stroke(
                &Path::line(Point::new(0.0, gy), Point::new(bounds.width, gy)),
                grid_stroke,
            );
            gy += step;
        }

        for t in &self.tiles {
            if t.z != target_z {
                continue;
            }
            let tx_z = (t.x as f64) * TILE_SIZE_PX;
            let ty_z = (t.y as f64) * TILE_SIZE_PX;
            let dcx = wrapped_world_delta_x(tx_z + 128.0, cx_z, world_z_px);
            let dst_x = (w * 0.5 + (dcx - 128.0) * scale).floor() as f32;
            let dst_y = (h * 0.5 + (ty_z - cy_z) * scale).floor() as f32;
            let dim = (tile_draw.ceil() + 0.5) as f32;
            if dst_x + dim <= 0.0
                || dst_x >= bounds.width
                || dst_y + dim <= 0.0
                || dst_y >= bounds.height
            {
                continue;
            }
            let Some(handle) = resolve_tile_image_handle(&self.pub_key, t) else {
                continue;
            };
            tiles_frame.draw_image(
                Rectangle {
                    x: dst_x,
                    y: dst_y,
                    width: dim,
                    height: dim,
                },
                &handle,
            );
        }

        // Layer 2: Track polylines + custom-icon markers + label pills (strictly above tiles)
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
            vectors_frame.stroke(
                &path,
                Stroke::default()
                    .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.42))
                    .with_width(5.5)
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round),
            );
            vectors_frame.stroke(
                &path,
                Stroke::default()
                    .with_color(line_color)
                    .with_width(3.2)
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round),
            );
        }

        for marker in &self.markers {
            let (wx, wy) = lat_lon_to_world_px(marker.lat, marker.lon, self.zoom);
            let dx = wrapped_world_delta_x(wx, cx_cont, world_cont_px);
            let sx = (w * 0.5 + dx) as f32;
            let sy = (h * 0.5 + (wy - cy_cont)) as f32;
            if sx < -44.0 || sx > bounds.width + 44.0 || sy < -44.0 || sy > bounds.height + 44.0 {
                continue;
            }
            let is_sel = self
                .selected_marker_id
                .as_deref()
                .is_some_and(|id| id == marker.marker_id);
            let pin_tint = parse_hex_color(marker.color_hex.as_deref(), p.accent);
            let radius = if is_sel { 18.0 } else { 15.0 };

            // Drop shadow + optional heading nose pointer + circular badge
            vectors_frame.fill(
                &Path::circle(Point::new(sx, sy + 2.0), radius + 1.0),
                Color::from_rgba(0.0, 0.0, 0.0, 0.34),
            );
            if let Some(deg) = marker.heading_deg.filter(|d| d.is_finite()) {
                let rad = ((deg - 90.0) as f32).to_radians();
                let wing = 0.38_f32;
                let nose = Path::new(|b| {
                    b.move_to(Point::new(
                        sx + rad.cos() * (radius + 6.5),
                        sy + rad.sin() * (radius + 6.5),
                    ));
                    b.line_to(Point::new(
                        sx + (rad - wing).cos() * (radius - 0.5),
                        sy + (rad - wing).sin() * (radius - 0.5),
                    ));
                    b.line_to(Point::new(
                        sx + (rad + wing).cos() * (radius - 0.5),
                        sy + (rad + wing).sin() * (radius - 0.5),
                    ));
                    b.close();
                });
                vectors_frame.fill(&nose, if is_sel { Color::WHITE } else { pin_tint });
            }
            vectors_frame.fill(
                &Path::circle(Point::new(sx, sy), radius),
                if is_sel { pin_tint } else { p.bg_card },
            );
            vectors_frame.stroke(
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
            vectors_frame.fill_text(canvas::Text {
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
                    vectors_frame.fill(
                        &pill_bg,
                        Color {
                            a: 0.92,
                            ..p.bg_card
                        },
                    );
                    vectors_frame.stroke(
                        &pill_bg,
                        Stroke::default()
                            .with_color(p.border_subtle)
                            .with_width(0.8),
                    );
                    vectors_frame.fill_text(canvas::Text {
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

        (tiles_frame.into_geometry(), vectors_frame.into_geometry())
    }
}

/// Hardware-clipped interactive map widget that pushes dedicated scissor layers
/// (`renderer.with_layer(bounds.intersection(viewport), ...)`) for:
/// 1. Ocean backdrop + raster OpenStreetMap tiles, and
/// 2. Track polylines + custom-icon markers + label pills.
///
/// Unlike `iced::widget::Canvas` (which ignores `viewport` and emits `draw_image` quads directly
/// into the enclosing `Scrollable` layer without a scissor rect), `MapSurfaceWidget` strictly
/// confines all tile textures and vector overlays to the visible portion of the map card.
pub(crate) struct MapSurfaceWidget<Renderer = iced::Renderer> {
    width: Length,
    height: Length,
    is_fullscreen: bool,
    program: MapCanvasProgram,
    renderer_: PhantomData<Renderer>,
}

impl<Renderer> MapSurfaceWidget<Renderer> {
    pub(crate) fn new(program: MapCanvasProgram, height: Length, is_fullscreen: bool) -> Self {
        Self {
            width: Length::Fill,
            height,
            is_fullscreen,
            program,
            renderer_: PhantomData,
        }
    }
}

impl<Renderer> Widget<UiAction, Theme, Renderer> for MapSurfaceWidget<Renderer>
where
    Renderer: geometry::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<MapCanvasDragState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(MapCanvasDragState::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = layout::atomic(limits, self.width, self.height);
        record_measured_map_size(&self.program.map_id, self.is_fullscreen, node.size());
        node
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiAction>,
        viewport: &Rectangle,
    ) -> event::Status {
        let Event::Mouse(mouse_event) = event else {
            return event::Status::Ignored;
        };
        let bounds = layout.bounds();
        let visible_bounds = bounds.intersection(viewport);
        let state = tree.state.downcast_mut::<MapCanvasDragState>();
        let (status, action) =
            self.program
                .handle_mouse_event(state, mouse_event, bounds, visible_bounds, cursor);
        if let Some(msg) = action {
            shell.publish(msg);
        }
        status
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<MapCanvasDragState>();
        if state.dragging {
            return mouse::Interaction::Grabbing;
        }
        let Some(visible_bounds) = bounds.intersection(viewport) else {
            return mouse::Interaction::default();
        };
        if !cursor.is_over(visible_bounds) {
            return mouse::Interaction::default();
        }
        if let Some(pos) = cursor.position_in(bounds) {
            if self.program.marker_hit_test(bounds, pos).is_some() {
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
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        record_measured_map_size(&self.program.map_id, self.is_fullscreen, bounds.size());
        let Some(clipped_viewport) = bounds.intersection(viewport) else {
            return;
        };
        if clipped_viewport.width < 1.0 || clipped_viewport.height < 1.0 {
            return;
        }

        let (tiles_geom, vectors_geom) = self.program.draw_layers(renderer, bounds);
        let offset = Vector::new(bounds.x, bounds.y);

        renderer.with_layer(clipped_viewport, |renderer| {
            renderer.with_translation(offset, |renderer| {
                renderer.draw_geometry(tiles_geom);
            });
        });

        renderer.with_layer(clipped_viewport, |renderer| {
            renderer.with_translation(offset, |renderer| {
                renderer.draw_geometry(vectors_geom);
            });
        });
    }
}

impl<'a, Renderer> From<MapSurfaceWidget<Renderer>> for Element<'a, UiAction, Theme, Renderer>
where
    Renderer: 'a + geometry::Renderer,
{
    fn from(widget: MapSurfaceWidget<Renderer>) -> Self {
        Element::new(widget)
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_map_camera_and_size(
    map_id: &str,
    initial_center_lat: f64,
    initial_center_lon: f64,
    initial_zoom: f64,
    markers: &[UiMapMarker],
    ctx: &UiRenderCtx<'_>,
    default_height_px: u32,
    is_fullscreen: bool,
) -> (f64, f64, f64, Option<String>, u32, u32) {
    let measured = lookup_measured_map_size(map_id, is_fullscreen);
    let default_w = if is_fullscreen { 1040 } else { 720 };
    if let Some(st) = ctx.map_states.get(map_id) {
        let follow_initial =
            !st.user_moved_camera || (st.last_marker_count == 0 && !markers.is_empty());
        let (c_lat, c_lon, z) = if follow_initial {
            (
                initial_center_lat,
                initial_center_lon,
                initial_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64),
            )
        } else {
            (
                st.center_lat,
                st.center_lon,
                st.zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64),
            )
        };
        let (w_px, h_px) = measured.unwrap_or((
            st.width_px.max(120),
            if is_fullscreen {
                st.height_px.max(default_height_px)
            } else {
                default_height_px
            },
        ));
        let sel = st
            .selected_marker_id
            .as_ref()
            .filter(|id| markers.iter().any(|m| &m.marker_id == *id))
            .cloned();
        (c_lat, c_lon, z, sel, w_px, h_px)
    } else {
        let (w_px, h_px) = measured.unwrap_or((default_w, default_height_px));
        (
            initial_center_lat,
            initial_center_lon,
            initial_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64),
            None,
            w_px,
            h_px,
        )
    }
}

fn format_map_meta_summary(
    markers: &[UiMapMarker],
    tracks: &[UiMapTrack],
    zoom: f64,
) -> String {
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
    summary_parts.join(" · ")
}

#[allow(clippy::too_many_arguments)]
fn build_interactive_map_viewport<'a>(
    tree: &'a UiTree,
    map_id: &'a str,
    center_lat: f64,
    center_lon: f64,
    zoom: f64,
    selected_marker_id: Option<String>,
    width_px: u32,
    height_px: u32,
    tile_publisher: &'a Option<String>,
    tile_root_stream_id: &'a Option<String>,
    markers: &'a [UiMapMarker],
    tracks: &'a [UiMapTrack],
    ctx: &UiRenderCtx<'a>,
    viewport_height: Length,
    is_fullscreen: bool,
) -> Element<'a, UiAction> {
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);

    // Query with a +512px (1-tile all-around) overscan halo so adjacent tiles are pre-cached
    // and enter view seamlessly during continuous pan drags.
    let tiles = ctx.node.map_viewport_tiles(MapViewportQuery {
        map_id: map_id.to_string(),
        center_lat,
        center_lon,
        zoom,
        width_px: width_px.saturating_add(512).min(4096),
        height_px: height_px.saturating_add(512).min(4096),
        tile_publisher: tile_publisher.clone(),
        tile_root_stream_id: tile_root_stream_id.clone(),
    });
    let target_z_u8 = (zoom.round() as i32).clamp(0, MAX_MAP_ZOOM as i32) as u8;
    if tiles.is_empty() || tiles.iter().any(|t| t.source_z < target_z_u8) {
        DESKTOP_MAP_SAW_BLURRY_IN_VIEW.store(true, Ordering::Relaxed);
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

    let map_surface: Element<'a, UiAction> =
        MapSurfaceWidget::new(program, viewport_height, is_fullscreen).into();

    // High-contrast floating zoom / fit / expand controls
    let zoom_in_z = (zoom.floor() + 1.0).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
    let zoom_out_z = (zoom.ceil() - 1.0).clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM as f64);
    let mut ctrl_col = column![
        map_hud_icon_button(
            "+",
            "Zoom in",
            UiAction::Map(MapUiAction::SetCamera {
                map_id: map_id.to_string(),
                center_lat,
                center_lon,
                zoom: zoom_in_z,
                width_px,
                height_px,
            }),
            dark,
        ),
        map_hud_icon_button(
            "−",
            "Zoom out",
            UiAction::Map(MapUiAction::SetCamera {
                map_id: map_id.to_string(),
                center_lat,
                center_lon,
                zoom: zoom_out_z,
                width_px,
                height_px,
            }),
            dark,
        ),
    ]
    .spacing(5)
    .align_x(Alignment::Center);

    if !markers.is_empty() || !tracks.is_empty() {
        let mut all_pts: Vec<(f64, f64)> = markers.iter().map(|m| (m.lat, m.lon)).collect();
        for tr in tracks {
            for pt in &tr.points {
                all_pts.push((pt.lat, pt.lon));
            }
        }
        let (flat, flon, fz) = auto_fit_bounds_camera(&all_pts, width_px as f64, height_px as f64);
        ctrl_col = ctrl_col.push(map_hud_icon_button(
            "⊡",
            "Fit all places & tracks",
            UiAction::Map(MapUiAction::FitBounds {
                map_id: map_id.to_string(),
                center_lat: flat,
                center_lon: flon,
                zoom: fz,
                width_px,
                height_px,
            }),
            dark,
        ));
    }

    if !is_fullscreen {
        ctrl_col = ctrl_col.push(map_hud_icon_button(
            "⛶",
            "Expand map",
            UiAction::Map(MapUiAction::ToggleExpand {
                map_id: Some(map_id.to_string()),
            }),
            dark,
        ));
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
        opaque(render_place_card_overlay(
            tree, map_id, m, zoom, width_px, height_px, dark,
        ))
    } else {
        row![
            horizontal_space(),
            container(text(attrib_text).size(10).color(p.text_muted))
                .padding([2, 7])
                .style(move |_t: &iced::Theme| container::Style {
                    background: Some(
                        Color {
                            a: 0.90,
                            ..p.bg_card
                        }
                        .into(),
                    ),
                    border: Border {
                        color: p.border_subtle,
                        width: 0.75,
                        radius: 5.0.into(),
                    },
                    ..Default::default()
                }),
        ]
        .width(Length::Fill)
        .into()
    };

    let hud_overlay = column![
        row![horizontal_space(), opaque(ctrl_col)].width(Length::Fill),
        iced::widget::vertical_space(),
        overlay_bottom,
    ]
    .padding(10)
    .width(Length::Fill)
    .height(viewport_height);

    let layered = stack![map_surface, hud_overlay]
        .width(Length::Fill)
        .height(viewport_height);

    container(layered)
        .width(Length::Fill)
        .height(viewport_height)
        .clip(true)
        .style(move |_t: &iced::Theme| container::Style {
            border: Border {
                color: p.border_subtle,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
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
    is_embedded: bool,
) -> Element<'a, UiAction> {
    let dark = ctx.dark;
    let p = Palette::for_theme(dark);
    let highlighted = node.on_stack || node.sealed_in_tos_stream;
    let vp_height = if is_embedded {
        EMBEDDED_MAP_HEIGHT
    } else {
        STANDALONE_MAP_HEIGHT
    };

    let (center_lat, center_lon, zoom, selected_marker_id, width_px, height_px) =
        resolve_map_camera_and_size(
            map_id,
            initial_center_lat,
            initial_center_lon,
            initial_zoom,
            markers,
            ctx,
            vp_height.round() as u32,
            false,
        );

    let viewport = build_interactive_map_viewport(
        tree,
        map_id,
        center_lat,
        center_lon,
        zoom,
        selected_marker_id,
        width_px,
        height_px,
        tile_publisher,
        tile_root_stream_id,
        markers,
        tracks,
        ctx,
        Length::Fixed(vp_height),
        false,
    );

    if is_embedded {
        return viewport;
    }

    let meta_str = format_map_meta_summary(markers, tracks, zoom);
    let display_title = if title.trim().is_empty() { "Map" } else { title };

    let mut header = row![
        text("🗺️").size(16).font(EMOJI_FONT),
        selectable_text(display_title)
            .size(14)
            .font(Font {
                weight: FontWeight::Bold,
                ..Font::DEFAULT
            })
            .color(p.text_primary),
        text(meta_str).size(11).color(p.text_muted),
        horizontal_space(),
        button(text("⛶ Expand").size(11))
            .padding([3, 9])
            .style(subtle_button(dark, false, 6.0))
            .on_press(UiAction::Map(MapUiAction::ToggleExpand {
                map_id: Some(map_id.to_string()),
            })),
    ]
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

    let mut card_body = column![].spacing(8).width(Length::Fill);
    if show_actions {
        if let Some(ref parent) = node.responds_to {
            card_body = card_body.push(crate::ui_tree::responds_to_chip(parent, dark));
        }
    }
    card_body = card_body.push(header).push(viewport);
    if show_actions {
        if !ctx.in_stack_inspector {
            if let Some(ref sr) = node.scope_rollup {
                card_body = card_body.push(crate::ui_tree::scope_rollup_banner(sr, dark));
            }
        }
        if let Some(rel_bar) = crate::ui_tree::relations_footer_row(
            node.item_handle.as_ref(),
            node.item_id.as_ref(),
            node.response_count,
            node.cited_by_count,
            display_title.to_string(),
            !ctx.in_stack_inspector && node.scope_rollup.is_none(),
            true,
            ctx,
        ) {
            card_body = card_body.push(rel_bar);
        }
        return container(card_body)
            .padding(10)
            .width(Length::Fill)
            .style(card_box(dark, highlighted, 10.0))
            .into();
    }

    // Direct child of a `UiKind::Message` bubble (`show_actions == false, is_embedded == false`):
    // render header + viewport directly inside the outer message bubble without double card chrome.
    card_body.into()
}

pub fn render_expanded_map_modal<'a>(
    tree: &'a UiTree,
    node: &'a UiNode,
    ctx: &UiRenderCtx<'a>,
) -> Option<Element<'a, UiAction>> {
    let UiKind::Map {
        ref map_id,
        ref title,
        initial_center_lat,
        initial_center_lon,
        initial_zoom,
        ref tile_publisher,
        ref tile_root_stream_id,
        ref markers,
        ref tracks,
    } = node.kind
    else {
        return None;
    };

    let dark = ctx.dark;
    let p = Palette::for_theme(dark);
    let (center_lat, center_lon, zoom, selected_marker_id, width_px, height_px) =
        resolve_map_camera_and_size(
            map_id,
            initial_center_lat,
            initial_center_lon,
            initial_zoom,
            markers,
            ctx,
            640,
            true,
        );

    let meta_str = format_map_meta_summary(markers, tracks, zoom);
    let display_title = if title.trim().is_empty() {
        "Map"
    } else {
        title.as_str()
    };

    let mut modal_header = row![
        text("🗺️").size(17).font(EMOJI_FONT),
        selectable_text(display_title)
            .size(15)
            .font(Font {
                weight: FontWeight::Bold,
                ..Font::DEFAULT
            })
            .color(p.text_primary),
        container(
            text(meta_str)
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted),
        )
        .padding([2, 7])
        .style(chip_box(dark, 6.0)),
        horizontal_space(),
        text("Drag to pan · Wheel / double-click to zoom")
            .size(11)
            .color(p.text_muted),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    if let Some(ref h) = node.item_handle {
        modal_header = modal_header.push(plus_stack_button(
            h,
            node.on_stack,
            node.sealed_in_tos_stream,
            dark,
        ));
    }
    modal_header = modal_header.push(
        button(text("✕ Close (Esc)").size(12))
            .padding([5, 11])
            .style(subtle_button(dark, false, 7.0))
            .on_press(UiAction::Map(MapUiAction::ToggleExpand { map_id: None })),
    );

    let viewport = build_interactive_map_viewport(
        tree,
        map_id,
        center_lat,
        center_lon,
        zoom,
        selected_marker_id,
        width_px,
        height_px,
        tile_publisher,
        tile_root_stream_id,
        markers,
        tracks,
        ctx,
        Length::Fill,
        true,
    );

    Some(
        container(
            column![modal_header, horizontal_rule(1), viewport]
                .spacing(10)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_box(dark, true, 12.0))
        .into(),
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::graphics::cache::{self, Cached};
    use iced::advanced::graphics::geometry::frame::Backend as FrameBackend;
    use iced::advanced::renderer::Quad;
    use iced::advanced::{Clipboard, Renderer as _};
    use iced::{Radians, Transformation};

    #[derive(Debug, Clone, Default)]
    struct RecordedGeometry {
        fills: usize,
        strokes: usize,
        images: usize,
        texts: usize,
    }

    impl Cached for RecordedGeometry {
        type Cache = Self;
        fn load(cache: &Self::Cache) -> Self {
            cache.clone()
        }
        fn cache(self, _group: cache::Group, _previous: Option<Self::Cache>) -> Self::Cache {
            self
        }
    }

    #[derive(Default)]
    struct RecordingFrame {
        size: Size,
        geom: RecordedGeometry,
    }

    impl FrameBackend for RecordingFrame {
        type Geometry = RecordedGeometry;
        fn width(&self) -> f32 {
            self.size.width
        }
        fn height(&self) -> f32 {
            self.size.height
        }
        fn size(&self) -> Size {
            self.size
        }
        fn center(&self) -> Point {
            Point::new(self.size.width * 0.5, self.size.height * 0.5)
        }
        fn push_transform(&mut self) {}
        fn pop_transform(&mut self) {}
        fn translate(&mut self, _translation: Vector) {}
        fn rotate(&mut self, _angle: impl Into<Radians>) {}
        fn scale(&mut self, _scale: impl Into<f32>) {}
        fn scale_nonuniform(&mut self, _scale: impl Into<Vector>) {}
        fn draft(&mut self, clip_bounds: Rectangle) -> Self {
            Self {
                size: clip_bounds.size(),
                geom: RecordedGeometry::default(),
            }
        }
        fn paste(&mut self, frame: Self) {
            self.geom.fills += frame.geom.fills;
            self.geom.strokes += frame.geom.strokes;
            self.geom.images += frame.geom.images;
            self.geom.texts += frame.geom.texts;
        }
        fn stroke<'a>(&mut self, _path: &Path, _stroke: impl Into<Stroke<'a>>) {
            self.geom.strokes += 1;
        }
        fn stroke_rectangle<'a>(
            &mut self,
            _top_left: Point,
            _size: Size,
            _stroke: impl Into<Stroke<'a>>,
        ) {
            self.geom.strokes += 1;
        }
        fn fill(&mut self, _path: &Path, _fill: impl Into<canvas::Fill>) {
            self.geom.fills += 1;
        }
        fn fill_text(&mut self, _text: impl Into<canvas::Text>) {
            self.geom.texts += 1;
        }
        fn fill_rectangle(
            &mut self,
            _top_left: Point,
            _size: Size,
            _fill: impl Into<canvas::Fill>,
        ) {
            self.geom.fills += 1;
        }
        fn draw_image(&mut self, _bounds: Rectangle, _image: impl Into<canvas::Image>) {
            self.geom.images += 1;
        }
        fn draw_svg(&mut self, _bounds: Rectangle, _svg: impl Into<iced::advanced::svg::Svg>) {}
        fn into_geometry(self) -> Self::Geometry {
            self.geom
        }
    }

    #[derive(Default)]
    struct RecordingGeoRenderer {
        layer_stack: Vec<Rectangle>,
        drawn_layers: Vec<(Option<Rectangle>, RecordedGeometry)>,
    }

    impl iced::advanced::Renderer for RecordingGeoRenderer {
        fn start_layer(&mut self, bounds: Rectangle) {
            self.layer_stack.push(bounds);
        }
        fn end_layer(&mut self) {
            self.layer_stack.pop();
        }
        fn start_transformation(&mut self, _transformation: Transformation) {}
        fn end_transformation(&mut self) {}
        fn fill_quad(&mut self, _quad: Quad, _background: impl Into<Background>) {}
        fn clear(&mut self) {
            self.layer_stack.clear();
            self.drawn_layers.clear();
        }
    }

    impl geometry::Renderer for RecordingGeoRenderer {
        type Geometry = RecordedGeometry;
        type Frame = RecordingFrame;
        fn new_frame(&self, size: Size) -> Self::Frame {
            RecordingFrame {
                size,
                geom: RecordedGeometry::default(),
            }
        }
        fn draw_geometry(&mut self, geometry: Self::Geometry) {
            self.drawn_layers
                .push((self.layer_stack.last().copied(), geometry));
        }
    }

    struct NoopClipboard;
    impl Clipboard for NoopClipboard {
        fn read(&self, _kind: iced::advanced::clipboard::Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _kind: iced::advanced::clipboard::Kind, _contents: String) {}
    }

    fn tiny_png_bytes() -> Vec<u8> {
        let img = ::image::RgbaImage::from_pixel(4, 4, ::image::Rgba([40, 120, 200, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, ::image::ImageOutputFormat::Png)
            .unwrap();
        buf.into_inner()
    }

    fn sample_program() -> MapCanvasProgram {
        MapCanvasProgram {
            map_id: "test_flight_map".to_string(),
            pub_key: "pub_test".to_string(),
            center_lat: 35.6,
            center_lon: 139.7,
            zoom: 2.0,
            selected_marker_id: None,
            tiles: vec![MapRenderedTile {
                z: 2,
                x: 3,
                y: 1,
                source_z: 2,
                source_x: 3,
                source_y: 1,
                uv_min_x: 0.0,
                uv_min_y: 0.0,
                uv_max_x: 1.0,
                uv_max_y: 1.0,
                png_bytes: tiny_png_bytes(),
            }],
            markers: vec![UiMapMarker {
                marker_id: "ua123".to_string(),
                lat: 35.6,
                lon: 139.7,
                icon: "✈️".to_string(),
                color_hex: Some("#38bdf8".to_string()),
                heading_deg: Some(62.0),
                title: "UA123".to_string(),
                subtitle: "In Flight".to_string(),
                summary_markdown: String::new(),
                doc_node: None,
                citation_target: None,
                item_handle: None,
            }],
            tracks: vec![UiMapTrack {
                track_id: "route".to_string(),
                color_hex: Some("#38bdf8".to_string()),
                points: vec![
                    subverse_core::ui_model::UiMapPoint {
                        lat: 35.0,
                        lon: 138.5,
                    },
                    subverse_core::ui_model::UiMapPoint {
                        lat: 35.6,
                        lon: 139.7,
                    },
                ],
            }],
            dark: true,
        }
    }

    #[test]
    fn map_surface_scissors_to_scroll_viewport_and_layers_vectors_above_tiles() {
        let mut widget = MapSurfaceWidget::<RecordingGeoRenderer>::new(
            sample_program(),
            Length::Fixed(250.0),
            false,
        );
        let mut tree =
            Tree::new(&widget as &dyn Widget<UiAction, Theme, RecordingGeoRenderer>);
        let mut renderer = RecordingGeoRenderer::default();
        let limits = layout::Limits::new(Size::ZERO, Size::new(816.0, 250.0));
        let mut node = widget.layout(&mut tree, &renderer, &limits);
        node.move_to_mut(Point::new(30.0, 220.0));

        // Scrollable viewport clips bottom 60px of the map card (`y = 60..410` -> visible `y = 220..410`, height 190).
        let partial_scroll_vp = Rectangle {
            x: 0.0,
            y: 60.0,
            width: 1000.0,
            height: 350.0,
        };
        widget.draw(
            &tree,
            &mut renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &partial_scroll_vp,
        );

        let expected_clip = Rectangle {
            x: 30.0,
            y: 220.0,
            width: 816.0,
            height: 190.0,
        };
        assert_eq!(
            renderer.drawn_layers.len(),
            2,
            "expected separate scissored layers for raster tiles and vector tracks/markers"
        );
        assert_eq!(renderer.drawn_layers[0].0, Some(expected_clip));
        assert_eq!(renderer.drawn_layers[1].0, Some(expected_clip));
        assert!(
            renderer.drawn_layers[0].1.images >= 1,
            "base layer must contain raster map tile images"
        );
        assert_eq!(
            renderer.drawn_layers[1].1.images, 0,
            "upper vector/marker layer must contain zero raster images so opaque tiles never cover tracks or pins"
        );
        assert!(
            renderer.drawn_layers[1].1.strokes >= 2
                && renderer.drawn_layers[1].1.fills >= 3
                && renderer.drawn_layers[1].1.texts >= 2,
            "upper layer must draw track polylines, marker badge + heading pointer, and marker labels: {:?}",
            renderer.drawn_layers[1].1
        );

        // Offscreen region below `partial_scroll_vp` (`y = 430`, inside `bounds` 220..470 but outside `60..410`)
        // must NOT steal mouse hover cursor or clicks/wheel events from the bottom composer bar!
        let offscreen_cursor = mouse::Cursor::Available(Point::new(200.0, 430.0));
        assert_eq!(
            widget.mouse_interaction(
                &tree,
                Layout::new(&node),
                offscreen_cursor,
                &partial_scroll_vp,
                &renderer,
            ),
            mouse::Interaction::default()
        );
        let mut published = Vec::new();
        let mut shell = Shell::new(&mut published);
        let mut cb = NoopClipboard;
        let status = widget.on_event(
            &mut tree,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Layout::new(&node),
            offscreen_cursor,
            &renderer,
            &mut cb,
            &mut shell,
            &partial_scroll_vp,
        );
        assert_eq!(status, event::Status::Ignored);

        // Completely scrolled offscreen -> draws zero layers.
        renderer.clear();
        let completely_above_vp = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 180.0,
        };
        widget.draw(
            &tree,
            &mut renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &completely_above_vp,
        );
        assert!(renderer.drawn_layers.is_empty());
    }
}

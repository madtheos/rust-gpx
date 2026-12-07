// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Mathews Sunny
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, CornerRadius, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};

use crate::gpx_doc::{GeoBounds, GpxSummary, TrackNode, TrackSummary};

const TILE_SIZE: f64 = 256.0;
const MAX_LAT: f64 = 85.05112878;
const MAX_CACHED_TILES: usize = 256;
const TILE_RETRY_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MapLayer {
    OpenStreetMap,
    OpenTopoMap,
    CartoLight,
    CartoDark,
    OfflineGrid,
}

impl MapLayer {
    pub const ALL: [MapLayer; 5] = [
        MapLayer::OpenStreetMap,
        MapLayer::OpenTopoMap,
        MapLayer::CartoLight,
        MapLayer::CartoDark,
        MapLayer::OfflineGrid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MapLayer::OpenStreetMap => "OpenStreetMap",
            MapLayer::OpenTopoMap => "OpenTopoMap",
            MapLayer::CartoLight => "Carto Positron",
            MapLayer::CartoDark => "Carto Dark",
            MapLayer::OfflineGrid => "Offline Grid",
        }
    }

    pub fn attribution(self) -> &'static str {
        match self {
            MapLayer::OpenStreetMap => "© OpenStreetMap contributors",
            MapLayer::OpenTopoMap => "© OpenStreetMap, © OpenTopoMap (CC-BY-SA)",
            MapLayer::CartoLight | MapLayer::CartoDark => "© OpenStreetMap, © CARTO",
            MapLayer::OfflineGrid => "Offline Coordinate Grid",
        }
    }

    pub fn max_zoom(self) -> u8 {
        match self {
            MapLayer::OpenTopoMap => 17,
            _ => 19,
        }
    }

    fn tile_url(self, z: u8, x: u32, y: u32) -> Option<String> {
        match self {
            MapLayer::OpenStreetMap => {
                Some(format!("https://tile.openstreetmap.org/{z}/{x}/{y}.png"))
            }
            MapLayer::OpenTopoMap => {
                Some(format!("https://a.tile.opentopomap.org/{z}/{x}/{y}.png"))
            }
            MapLayer::CartoLight => Some(format!(
                "https://a.basemaps.cartocdn.com/light_all/{z}/{x}/{y}.png"
            )),
            MapLayer::CartoDark => Some(format!(
                "https://a.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png"
            )),
            MapLayer::OfflineGrid => None,
        }
    }

    pub fn is_dark_basemap(self) -> bool {
        matches!(self, MapLayer::CartoDark)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TileKey {
    layer: MapLayer,
    z: u8,
    x: u32,
    y: u32,
}

struct FetchedTile {
    key: TileKey,
    result: Result<ColorImage, String>,
}

enum TileState {
    Loading,
    Ready {
        texture: TextureHandle,
        last_used: u64,
    },
    Failed {
        at: Instant,
    },
}

pub struct TileManager {
    tiles: HashMap<TileKey, TileState>,
    in_flight: Arc<Mutex<HashSet<TileKey>>>,
    tx: Sender<FetchedTile>,
    rx: Receiver<FetchedTile>,
    frame_tick: u64,
    active_workers: Arc<Mutex<usize>>,
    agent: ureq::Agent,
}

impl Default for TileManager {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .user_agent("rust-gpx-viewer/0.1 (desktop GPX editor)")
            .build();
        Self {
            tiles: HashMap::new(),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            tx,
            rx,
            frame_tick: 0,
            active_workers: Arc::new(Mutex::new(0)),
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl TileManager {
    pub fn poll_uploads(&mut self, ctx: &egui::Context) {
        self.frame_tick = self.frame_tick.wrapping_add(1);
        while let Ok(fetched) = self.rx.try_recv() {
            match fetched.result {
                Ok(image) => {
                    let name = format!(
                        "tile_{:?}_{}_{}_{}",
                        fetched.key.layer, fetched.key.z, fetched.key.x, fetched.key.y
                    );
                    let texture =
                        ctx.load_texture(name, image, TextureOptions::LINEAR);
                    self.tiles.insert(
                        fetched.key,
                        TileState::Ready {
                            texture,
                            last_used: self.frame_tick,
                        },
                    );
                    self.evict_if_needed();
                }
                Err(_) => {
                    self.tiles.insert(
                        fetched.key,
                        TileState::Failed { at: Instant::now() },
                    );
                }
            }
        }
    }

    fn get_or_request(&mut self, key: TileKey, ctx: &egui::Context) -> Option<&TextureHandle> {
        if let Some(state) = self.tiles.get_mut(&key) {
            match state {
                TileState::Ready { last_used, .. } => {
                    *last_used = self.frame_tick;
                    if let Some(TileState::Ready { texture, .. }) = self.tiles.get(&key) {
                        return Some(texture);
                    }
                    return None;
                }
                TileState::Loading => return None,
                TileState::Failed { at } => {
                    if at.elapsed() < TILE_RETRY_BACKOFF {
                        return None;
                    }
                }
            }
        }

        let Some(url) = key.layer.tile_url(key.z, key.x, key.y) else {
            return None;
        };

        {
            let workers = *self.active_workers.lock().unwrap();
            if workers >= 6 {
                return None;
            }
            let mut flight = self.in_flight.lock().unwrap();
            if flight.contains(&key) {
                return None;
            }
            flight.insert(key);
        }

        self.tiles.insert(key, TileState::Loading);

        let tx = self.tx.clone();
        let in_flight = Arc::clone(&self.in_flight);
        let active_workers = Arc::clone(&self.active_workers);
        let agent = self.agent.clone();
        let ctx_clone = ctx.clone();

        std::thread::spawn(move || {
            {
                let mut w = active_workers.lock().unwrap();
                *w += 1;
            }
            let result = fetch_and_decode_tile(&agent, &url);
            {
                let mut flight = in_flight.lock().unwrap();
                flight.remove(&key);
            }
            {
                let mut w = active_workers.lock().unwrap();
                *w = w.saturating_sub(1);
            }
            let _ = tx.send(FetchedTile { key, result });
            ctx_clone.request_repaint();
        });

        None
    }

    pub fn clear_failed(&mut self) {
        self.tiles
            .retain(|_, state| !matches!(state, TileState::Failed { .. }));
    }

    fn evict_if_needed(&mut self) {
        let ready_count = self
            .tiles
            .values()
            .filter(|s| matches!(s, TileState::Ready { .. }))
            .count();
        if ready_count <= MAX_CACHED_TILES {
            return;
        }
        let mut ready_keys: Vec<(TileKey, u64)> = self
            .tiles
            .iter()
            .filter_map(|(k, v)| match v {
                TileState::Ready { last_used, .. } => Some((*k, *last_used)),
                _ => None,
            })
            .collect();
        ready_keys.sort_by_key(|(_, tick)| *tick);
        let remove_n = ready_keys.len().saturating_sub(MAX_CACHED_TILES);
        for (k, _) in ready_keys.into_iter().take(remove_n) {
            self.tiles.remove(&k);
        }
    }
}

fn fetch_and_decode_tile(agent: &ureq::Agent, url: &str) -> Result<ColorImage, String> {
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let bytes = resp
        .body_mut()
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let dyn_img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let rgba = dyn_img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

#[derive(Debug, Clone)]
pub struct MapCamera {
    pub center_lat: f64,
    pub center_lon: f64,
    pub zoom: f64,
}

impl Default for MapCamera {
    fn default() -> Self {
        Self {
            center_lat: 20.0,
            center_lon: 0.0,
            zoom: 2.0,
        }
    }
}

impl MapCamera {
    pub fn fit_bounds(&mut self, bounds: &GeoBounds, viewport_size: Vec2) {
        let w = (viewport_size.x as f64).max(200.0);
        let h = (viewport_size.y as f64).max(200.0);

        let (x_min, y_max) = lat_lon_to_norm(bounds.min_lat, bounds.min_lon);
        let (x_max, y_min) = lat_lon_to_norm(bounds.max_lat, bounds.max_lon);

        let cx = (x_min + x_max) * 0.5;
        let cy = (y_min + y_max) * 0.5;
        let (lat, lon) = norm_to_lat_lon(cx, cy);
        self.center_lat = lat;
        self.center_lon = lon;

        let span_x = (x_max - x_min).abs().max(1e-6);
        let span_y = (y_max - y_min).abs().max(1e-6);

        let padding = 0.78;
        let zoom_x = ((w * padding) / (TILE_SIZE * span_x)).log2();
        let zoom_y = ((h * padding) / (TILE_SIZE * span_y)).log2();
        self.zoom = zoom_x.min(zoom_y).clamp(2.0, 17.5);
    }

    pub fn center_on(&mut self, lat: f64, lon: f64) {
        self.center_lat = lat.clamp(-MAX_LAT, MAX_LAT);
        self.center_lon = wrap_lon(lon);
    }

    pub fn lat_lon_to_screen(&self, lat: f64, lon: f64, rect: Rect) -> Pos2 {
        let world_px = TILE_SIZE * 2.0_f64.powf(self.zoom);
        let (cx, cy) = lat_lon_to_norm(self.center_lat, self.center_lon);
        let (px, py) = lat_lon_to_norm(lat, lon);
        let dx = (px - cx) * world_px;
        let dy = (py - cy) * world_px;
        Pos2::new(rect.center().x + dx as f32, rect.center().y + dy as f32)
    }

    pub fn screen_to_lat_lon(&self, pos: Pos2, rect: Rect) -> (f64, f64) {
        let world_px = TILE_SIZE * 2.0_f64.powf(self.zoom);
        let (cx, cy) = lat_lon_to_norm(self.center_lat, self.center_lon);
        let dx = (pos.x - rect.center().x) as f64 / world_px;
        let dy = (pos.y - rect.center().y) as f64 / world_px;
        norm_to_lat_lon(cx + dx, cy + dy)
    }
}

pub fn lat_lon_to_norm(lat: f64, lon: f64) -> (f64, f64) {
    let lat_c = lat.clamp(-MAX_LAT, MAX_LAT);
    let x = (lon + 180.0) / 360.0;
    let lat_rad = lat_c.to_radians();
    let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / PI) * 0.5;
    (x, y)
}

pub fn norm_to_lat_lon(x: f64, y: f64) -> (f64, f64) {
    let lon = wrap_lon(x * 360.0 - 180.0);
    let n = PI - 2.0 * PI * y.clamp(0.0, 1.0);
    let lat = (0.5 * (n.exp() - (-n).exp())).atan().to_degrees();
    (lat.clamp(-MAX_LAT, MAX_LAT), lon)
}

fn wrap_lon(lon: f64) -> f64 {
    ((lon + 180.0).rem_euclid(360.0)) - 180.0
}

pub struct MapRenderParams<'a> {
    pub summary: Option<&'a GpxSummary>,
    pub active_track_idx: usize,
    pub selected_node_idx: Option<usize>,
    pub external_hovered_node_idx: Option<usize>,
    pub include_split_node_in_both: bool,
    pub layer: MapLayer,
    pub show_all_nodes: bool,
    pub show_waypoints: bool,
    pub dark_ui: bool,
}

#[allow(dead_code)]
pub struct MapInteractionResult {
    pub clicked_node_idx: Option<usize>,
    pub hovered_node_idx: Option<usize>,
    pub cursor_lat_lon: Option<(f64, f64)>,
}

pub fn draw_map(
    ui: &mut egui::Ui,
    camera: &mut MapCamera,
    tile_manager: &mut TileManager,
    params: &MapRenderParams<'_>,
) -> MapInteractionResult {
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    let ctx = ui.ctx();

    tile_manager.poll_uploads(ctx);

    // Handle pan
    if response.dragged_by(egui::PointerButton::Primary)
        || response.dragged_by(egui::PointerButton::Middle)
    {
        let delta = response.drag_delta();
        if delta != Vec2::ZERO {
            let world_px = TILE_SIZE * 2.0_f64.powf(camera.zoom);
            let (cx, cy) = lat_lon_to_norm(camera.center_lat, camera.center_lon);
            let new_cx = cx - delta.x as f64 / world_px;
            let new_cy = (cy - delta.y as f64 / world_px).clamp(0.02, 0.98);
            let (lat, lon) = norm_to_lat_lon(new_cx, new_cy);
            camera.center_lat = lat;
            camera.center_lon = lon;
        }
    }

    // Handle cursor-anchored scroll zoom
    let pointer_pos = response.hover_pos();
    if response.hovered() {
        let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() > 0.01 {
            let anchor_pos = pointer_pos.unwrap_or(rect.center());
            let (anchor_lat, anchor_lon) = camera.screen_to_lat_lon(anchor_pos, rect);
            let zoom_delta = (scroll_y / 120.0) as f64 * 0.65;
            camera.zoom = (camera.zoom + zoom_delta).clamp(2.0, 19.0);

            let world_px = TILE_SIZE * 2.0_f64.powf(camera.zoom);
            let (ax, ay) = lat_lon_to_norm(anchor_lat, anchor_lon);
            let dx = (anchor_pos.x - rect.center().x) as f64 / world_px;
            let dy = (anchor_pos.y - rect.center().y) as f64 / world_px;
            let (new_lat, new_lon) = norm_to_lat_lon(ax - dx, (ay - dy).clamp(0.02, 0.98));
            camera.center_lat = new_lat;
            camera.center_lon = new_lon;
        }
    }

    let painter = ui.painter_at(rect);

    // Background fill
    let bg_color = match params.layer {
        MapLayer::CartoDark => Color32::from_rgb(20, 24, 30),
        MapLayer::OfflineGrid if params.dark_ui => Color32::from_rgb(24, 28, 35),
        MapLayer::OfflineGrid => Color32::from_rgb(238, 242, 247),
        _ => Color32::from_rgb(228, 232, 236),
    };
    painter.rect_filled(rect, 0.0, bg_color);

    // Draw background grid (also serves as graceful fallback under unloaded/offline tiles)
    draw_coordinate_grid(&painter, rect, camera, params.layer.is_dark_basemap() || (params.layer == MapLayer::OfflineGrid && params.dark_ui));

    // Draw slippy map tiles if online layer selected
    if params.layer != MapLayer::OfflineGrid {
        draw_tiles(&painter, ctx, rect, camera, params.layer, tile_manager);
    }

    let mut hovered_node_idx: Option<usize> = None;
    let mut clicked_node_idx: Option<usize> = None;

    if let Some(summary) = params.summary {
        // Draw routes if present
        for rte in &summary.routes {
            if rte.points.len() >= 2 {
                let pts: Vec<Pos2> = rte
                    .points
                    .iter()
                    .map(|&(lat, lon)| camera.lat_lon_to_screen(lat, lon, rect))
                    .collect();
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(2.0, Color32::from_rgba_unmultiplied(168, 85, 247, 175)),
                ));
            }
        }

        // Draw non-active tracks gently for context
        for (idx, trk) in summary.tracks.iter().enumerate() {
            if idx != params.active_track_idx {
                draw_passive_track(&painter, camera, rect, trk);
            }
        }

        // Draw active track
        if let Some(active_trk) = summary.tracks.get(params.active_track_idx) {
            if let Some(pos) = pointer_pos
                && rect.contains(pos)
            {
                hovered_node_idx = find_nearest_node_on_screen(
                    active_trk,
                    camera,
                    rect,
                    pos,
                    24.0,
                );
            }

            if response.clicked()
                && let Some(pos) = response.interact_pointer_pos()
            {
                clicked_node_idx = find_nearest_node_on_screen(
                    active_trk,
                    camera,
                    rect,
                    pos,
                    24.0,
                );
            }

            let display_hover = hovered_node_idx.or(params.external_hovered_node_idx);

            draw_active_track(
                &painter,
                camera,
                rect,
                active_trk,
                params.selected_node_idx,
                display_hover,
                params.include_split_node_in_both,
                params.show_all_nodes,
            );
        }

        // Draw waypoints
        if params.show_waypoints {
            for wpt in &summary.waypoints {
                let screen = camera.lat_lon_to_screen(wpt.lat, wpt.lon, rect);
                if rect.expand(20.0).contains(screen) {
                    draw_waypoint_pin(&painter, screen, wpt.name.as_deref());
                }
            }
        }
    }

    // Hover tooltip on map
    if let (Some(summary), Some(hover_idx)) = (params.summary, hovered_node_idx)
        && let Some(trk) = summary.tracks.get(params.active_track_idx)
        && let Some(node) = trk.nodes.get(hover_idx)
    {
        let screen = camera.lat_lon_to_screen(node.lat, node.lon, rect);
        draw_node_tooltip(&painter, rect, screen, node);
    }

    let cursor_lat_lon = pointer_pos
        .filter(|p| rect.contains(*p))
        .map(|p| camera.screen_to_lat_lon(p, rect));

    draw_scale_bar(&painter, rect, camera, params.layer.is_dark_basemap() || (params.layer == MapLayer::OfflineGrid && params.dark_ui));
    draw_map_overlay_badges(
        &painter,
        rect,
        params.layer.attribution(),
        cursor_lat_lon,
    );

    MapInteractionResult {
        clicked_node_idx,
        hovered_node_idx,
        cursor_lat_lon,
    }
}

fn draw_tiles(
    painter: &egui::Painter,
    ctx: &egui::Context,
    rect: Rect,
    camera: &MapCamera,
    layer: MapLayer,
    tile_manager: &mut TileManager,
) {
    let tile_z = (camera.zoom.round() as i32).clamp(1, layer.max_zoom() as i32) as u8;
    let n = 1u32 << tile_z;
    let n_f = n as f64;
    let scale = 2.0_f64.powf(camera.zoom - tile_z as f64);
    let tile_screen_size = (TILE_SIZE * scale) as f32;

    let (tl_lat, tl_lon) = camera.screen_to_lat_lon(rect.left_top(), rect);
    let (br_lat, br_lon) = camera.screen_to_lat_lon(rect.right_bottom(), rect);
    let (nx0, ny0) = lat_lon_to_norm(tl_lat, tl_lon);
    let (nx1, ny1) = lat_lon_to_norm(br_lat, br_lon);

    let tx_min = (nx0 * n_f).floor() as i64;
    let tx_max = (nx1 * n_f).floor() as i64;
    let ty_min = (ny0 * n_f).floor().clamp(0.0, n_f - 1.0) as i64;
    let ty_max = (ny1 * n_f).floor().clamp(0.0, n_f - 1.0) as i64;

    let (cx, cy) = lat_lon_to_norm(camera.center_lat, camera.center_lon);
    let world_px = TILE_SIZE * 2.0_f64.powf(camera.zoom);

    for ty in ty_min..=ty_max {
        for tx in tx_min..=tx_max {
            let wrapped_tx = tx.rem_euclid(n as i64) as u32;
            let ty_u = ty as u32;

            let tile_norm_x = tx as f64 / n_f;
            let tile_norm_y = ty as f64 / n_f;
            let sx = rect.center().x + ((tile_norm_x - cx) * world_px) as f32;
            let sy = rect.center().y + ((tile_norm_y - cy) * world_px) as f32;
            let tile_rect = Rect::from_min_size(
                Pos2::new(sx, sy),
                Vec2::splat(tile_screen_size + 0.5),
            );

            let key = TileKey {
                layer,
                z: tile_z,
                x: wrapped_tx,
                y: ty_u,
            };
            if let Some(tex) = tile_manager.get_or_request(key, ctx) {
                painter.image(
                    tex.id(),
                    tile_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
    }
}

fn draw_coordinate_grid(painter: &egui::Painter, rect: Rect, camera: &MapCamera, dark: bool) {
    let line_color = if dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 18)
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 22)
    };
    let step = 64.0_f32;
    let mut x = rect.left() + ((rect.center().x - rect.left()) % step);
    while x < rect.right() {
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0, line_color),
        );
        x += step;
    }
    let mut y = rect.top() + ((rect.center().y - rect.top()) % step);
    while y < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, line_color),
        );
        y += step;
    }
    let _ = camera;
}

fn draw_passive_track(
    painter: &egui::Painter,
    camera: &MapCamera,
    rect: Rect,
    trk: &TrackSummary,
) {
    let mut seg_pts: Vec<Pos2> = Vec::new();
    let mut current_seg = None;
    for node in &trk.nodes {
        if current_seg != Some(node.seg_index) {
            if seg_pts.len() >= 2 {
                painter.add(egui::Shape::line(
                    std::mem::take(&mut seg_pts),
                    Stroke::new(2.5, Color32::from_rgba_unmultiplied(100, 116, 139, 150)),
                ));
            } else {
                seg_pts.clear();
            }
            current_seg = Some(node.seg_index);
        }
        seg_pts.push(camera.lat_lon_to_screen(node.lat, node.lon, rect));
    }
    if seg_pts.len() >= 2 {
        painter.add(egui::Shape::line(
            seg_pts,
            Stroke::new(2.5, Color32::from_rgba_unmultiplied(100, 116, 139, 150)),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_active_track(
    painter: &egui::Painter,
    camera: &MapCamera,
    rect: Rect,
    trk: &TrackSummary,
    selected_node_idx: Option<usize>,
    hovered_node_idx: Option<usize>,
    include_split_node_in_both: bool,
    show_all_nodes: bool,
) {
    if trk.nodes.is_empty() {
        return;
    }

    let casing_color = Color32::from_rgba_unmultiplied(15, 23, 42, 180);
    let normal_color = Color32::from_rgb(14, 165, 233); // Sky blue
    let part1_color = Color32::from_rgb(14, 165, 233); // Cyan/Blue
    let part2_color = Color32::from_rgb(249, 115, 22); // Orange

    if let Some(split_idx) = selected_node_idx {
        // Draw Part 1: 0..=split_idx
        let p1_end = (split_idx + 1).min(trk.nodes.len());
        draw_node_range_polylines(painter, camera, rect, &trk.nodes[..p1_end], casing_color, part1_color);

        // Draw Part 2: split_idx..N (or split_idx+1..N)
        let p2_start = if include_split_node_in_both {
            split_idx
        } else {
            (split_idx + 1).min(trk.nodes.len())
        };
        if p2_start < trk.nodes.len() {
            draw_node_range_polylines(
                painter,
                camera,
                rect,
                &trk.nodes[p2_start..],
                casing_color,
                part2_color,
            );
        }

        // If exclusive mode and same segment, show a thin dashed gap indicator
        if !include_split_node_in_both && split_idx + 1 < trk.nodes.len() {
            let a = &trk.nodes[split_idx];
            let b = &trk.nodes[split_idx + 1];
            if a.seg_index == b.seg_index {
                let pa = camera.lat_lon_to_screen(a.lat, a.lon, rect);
                let pb = camera.lat_lon_to_screen(b.lat, b.lon, rect);
                painter.add(egui::Shape::dashed_line(
                    &[pa, pb],
                    Stroke::new(2.0, Color32::from_rgb(234, 179, 8)),
                    6.0,
                    4.0,
                ));
            }
        }
    } else {
        draw_node_range_polylines(painter, camera, rect, &trk.nodes, casing_color, normal_color);
    }

    // Draw individual nodes when requested or zoomed in enough
    let mut last_drawn_pos: Option<Pos2> = None;
    for node in &trk.nodes {
        let pos = camera.lat_lon_to_screen(node.lat, node.lon, rect);
        if !rect.expand(12.0).contains(pos) {
            continue;
        }
        let spacing_ok = match last_drawn_pos {
            Some(prev) => prev.distance(pos) >= if show_all_nodes { 7.0 } else { 14.0 },
            None => true,
        };
        if show_all_nodes || spacing_ok {
            let dot_color = match selected_node_idx {
                Some(s) if node.global_index <= s => Color32::from_rgb(56, 189, 248),
                Some(_) => Color32::from_rgb(251, 146, 60),
                None => Color32::from_rgb(125, 211, 252),
            };
            painter.circle_filled(pos, 3.2, Color32::from_rgb(15, 23, 42));
            painter.circle_filled(pos, 2.2, dot_color);
            last_drawn_pos = Some(pos);
        }
    }

    // Start and End markers
    if let Some(first) = trk.nodes.first() {
        let p = camera.lat_lon_to_screen(first.lat, first.lon, rect);
        if rect.expand(20.0).contains(p) {
            draw_endpoint_badge(painter, p, "S", Color32::from_rgb(34, 197, 94));
        }
    }
    if trk.nodes.len() >= 2
        && let Some(last) = trk.nodes.last()
    {
        let p = camera.lat_lon_to_screen(last.lat, last.lon, rect);
        if rect.expand(20.0).contains(p) {
            draw_endpoint_badge(painter, p, "E", Color32::from_rgb(239, 68, 68));
        }
    }

    // Hovered node preview
    if let Some(h_idx) = hovered_node_idx
        && let Some(node) = trk.nodes.get(h_idx)
    {
        let p = camera.lat_lon_to_screen(node.lat, node.lon, rect);
        painter.circle_stroke(p, 8.5, Stroke::new(2.0, Color32::WHITE));
        painter.circle_filled(p, 4.5, Color32::from_rgb(250, 204, 21));
    }

    // Selected split node highlight
    if let Some(s_idx) = selected_node_idx
        && let Some(node) = trk.nodes.get(s_idx)
    {
        let p = camera.lat_lon_to_screen(node.lat, node.lon, rect);
        painter.circle_filled(p, 10.5, Color32::from_rgba_unmultiplied(250, 204, 21, 70));
        painter.circle_stroke(p, 10.5, Stroke::new(2.5, Color32::from_rgb(250, 204, 21)));
        painter.circle_filled(p, 5.0, Color32::from_rgb(15, 23, 42));
        painter.circle_filled(p, 3.5, Color32::from_rgb(250, 204, 21));
    }
}

fn draw_node_range_polylines(
    painter: &egui::Painter,
    camera: &MapCamera,
    rect: Rect,
    nodes: &[TrackNode],
    casing_color: Color32,
    line_color: Color32,
) {
    let mut seg_pts: Vec<Pos2> = Vec::new();
    let mut current_seg: Option<usize> = None;

    for node in nodes {
        if current_seg != Some(node.seg_index) {
            if seg_pts.len() >= 2 {
                painter.add(egui::Shape::line(seg_pts.clone(), Stroke::new(6.0, casing_color)));
                painter.add(egui::Shape::line(
                    std::mem::take(&mut seg_pts),
                    Stroke::new(3.5, line_color),
                ));
            } else {
                seg_pts.clear();
            }
            current_seg = Some(node.seg_index);
        }
        seg_pts.push(camera.lat_lon_to_screen(node.lat, node.lon, rect));
    }

    if seg_pts.len() >= 2 {
        painter.add(egui::Shape::line(seg_pts.clone(), Stroke::new(6.0, casing_color)));
        painter.add(egui::Shape::line(seg_pts, Stroke::new(3.5, line_color)));
    }
}

fn draw_endpoint_badge(painter: &egui::Painter, pos: Pos2, text: &str, fill: Color32) {
    painter.circle_filled(pos, 9.0, Color32::WHITE);
    painter.circle_filled(pos, 7.5, fill);
    painter.text(
        pos,
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(10.5),
        Color32::WHITE,
    );
}

fn draw_waypoint_pin(painter: &egui::Painter, pos: Pos2, label: Option<&str>) {
    painter.circle_filled(pos, 6.0, Color32::WHITE);
    painter.circle_filled(pos, 4.5, Color32::from_rgb(16, 185, 129));
    if let Some(name) = label
        && !name.is_empty()
    {
        let text_pos = pos + Vec2::new(9.0, -7.0);
        let galley = painter.layout_no_wrap(
            name.to_string(),
            egui::FontId::proportional(11.0),
            Color32::WHITE,
        );
        let bg_rect = Rect::from_min_size(text_pos - Vec2::new(3.0, 2.0), galley.size() + Vec2::new(6.0, 4.0));
        painter.rect_filled(bg_rect, 3.0, Color32::from_rgba_unmultiplied(15, 23, 42, 200));
        painter.galley(text_pos, galley, Color32::WHITE);
    }
}

fn draw_node_tooltip(painter: &egui::Painter, rect: Rect, screen: Pos2, node: &TrackNode) {
    let ele_str = node
        .ele
        .map_or_else(|| "n/a".to_string(), |e| format!("{e:.0} m"));
    let label = format!(
        "Node #{} | {:.2} km | Ele: {ele_str}",
        node.global_index + 1,
        node.cum_distance_m / 1000.0
    );
    let galley = painter.layout_no_wrap(label, egui::FontId::proportional(11.5), Color32::WHITE);
    let pad = Vec2::new(8.0, 5.0);
    let box_size = galley.size() + pad * 2.0;
    let mut top_left = screen + Vec2::new(12.0, -box_size.y - 10.0);
    if top_left.x + box_size.x > rect.right() - 8.0 {
        top_left.x = screen.x - box_size.x - 12.0;
    }
    if top_left.y < rect.top() + 8.0 {
        top_left.y = screen.y + 14.0;
    }
    let box_rect = Rect::from_min_size(top_left, box_size);
    painter.rect_filled(
        box_rect,
        CornerRadius::same(5),
        Color32::from_rgba_unmultiplied(15, 23, 42, 225),
    );
    painter.rect_stroke(
        box_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, Color32::from_rgb(71, 85, 105)),
        egui::StrokeKind::Inside,
    );
    painter.galley(top_left + pad, galley, Color32::WHITE);
}

fn draw_scale_bar(painter: &egui::Painter, rect: Rect, camera: &MapCamera, dark: bool) {
    let meters_per_px =
        156_543.03392 * camera.center_lat.to_radians().cos().abs() / 2.0_f64.powf(camera.zoom);
    let target_meters = meters_per_px * 110.0;
    let nice_steps = [
        10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0,
        50_000.0, 100_000.0, 200_000.0, 500_000.0, 1_000_000.0,
    ];
    let step_m = *nice_steps
        .iter()
        .find(|&&s| s >= target_meters)
        .unwrap_or(&1_000_000.0);
    let bar_px = (step_m / meters_per_px).clamp(30.0, 180.0) as f32;
    let label = if step_m >= 1000.0 {
        format!("{:.0} km", step_m / 1000.0)
    } else {
        format!("{step_m:.0} m")
    };

    let base = Pos2::new(rect.left() + 14.0, rect.bottom() - 16.0);
    let text_color = if dark { Color32::WHITE } else { Color32::from_rgb(15, 23, 42) };
    let bg_color = if dark {
        Color32::from_rgba_unmultiplied(15, 23, 42, 180)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 195)
    };
    let pill = Rect::from_min_max(
        Pos2::new(base.x - 6.0, base.y - 22.0),
        Pos2::new(base.x + bar_px + 8.0, base.y + 6.0),
    );
    painter.rect_filled(pill, CornerRadius::same(4), bg_color);

    painter.line_segment(
        [base, Pos2::new(base.x + bar_px, base.y)],
        Stroke::new(2.0, text_color),
    );
    painter.line_segment(
        [Pos2::new(base.x, base.y - 5.0), base],
        Stroke::new(2.0, text_color),
    );
    painter.line_segment(
        [
            Pos2::new(base.x + bar_px, base.y - 5.0),
            Pos2::new(base.x + bar_px, base.y),
        ],
        Stroke::new(2.0, text_color),
    );
    painter.text(
        Pos2::new(base.x + 2.0, base.y - 18.0),
        egui::Align2::LEFT_TOP,
        label,
        egui::FontId::proportional(11.0),
        text_color,
    );
}

fn draw_map_overlay_badges(
    painter: &egui::Painter,
    rect: Rect,
    attribution: &str,
    cursor_lat_lon: Option<(f64, f64)>,
) {
    let text = match cursor_lat_lon {
        Some((lat, lon)) => format!("{lat:.5}, {lon:.5}  |  {attribution}"),
        None => attribution.to_string(),
    };
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(10.5), Color32::WHITE);
    let pad = Vec2::new(7.0, 3.0);
    let box_size = galley.size() + pad * 2.0;
    let top_left = Pos2::new(
        rect.right() - box_size.x - 10.0,
        rect.bottom() - box_size.y - 10.0,
    );
    painter.rect_filled(
        Rect::from_min_size(top_left, box_size),
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(15, 23, 42, 185),
    );
    painter.galley(top_left + pad, galley, Color32::WHITE);
}

pub fn find_nearest_node_on_screen(
    trk: &TrackSummary,
    camera: &MapCamera,
    rect: Rect,
    target: Pos2,
    max_dist_px: f32,
) -> Option<usize> {
    let mut best_idx = None;
    let mut best_dist_sq = max_dist_px * max_dist_px;

    for node in &trk.nodes {
        let p = camera.lat_lon_to_screen(node.lat, node.lon, rect);
        let d_sq = p.distance_sq(target);
        if d_sq <= best_dist_sq {
            best_dist_sq = d_sq;
            best_idx = Some(node.global_index);
        }
    }
    best_idx
}


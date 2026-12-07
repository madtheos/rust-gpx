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

use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText, Stroke, Vec2};

use crate::gpx_doc::{
    GpxDocument, GpxError, GpxSummary, SplitOptions, SplitResult, TrackStats,
    paths_refer_to_same_file, save_gpx_excluding_original,
};
use crate::map_view::{MapCamera, MapLayer, MapRenderParams, TileManager, draw_map};
use crate::profile_chart::draw_elevation_profile;

pub struct GpxApp {
    doc: Option<GpxDocument>,
    summary: Option<GpxSummary>,
    original_path: Option<PathBuf>,

    active_track_idx: usize,
    selected_node_idx: Option<usize>,
    map_hovered_node_idx: Option<usize>,
    profile_hovered_node_idx: Option<usize>,

    include_split_node_in_both: bool,
    customize_track_names: bool,
    part1_name_input: String,
    part2_name_input: String,

    cached_split: Option<Result<SplitResult, String>>,
    part1_saved_path: Option<PathBuf>,
    part2_saved_path: Option<PathBuf>,

    camera: MapCamera,
    tile_manager: TileManager,
    map_layer: MapLayer,
    show_all_nodes: bool,
    show_waypoints: bool,
    show_elevation_panel: bool,
    dark_ui: bool,
    fit_pending: bool,
    last_map_size: Vec2,

    status_banner: Option<(bool, String)>, // (is_error, message)
}

impl GpxApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        let mut app = Self {
            doc: None,
            summary: None,
            original_path: None,
            active_track_idx: 0,
            selected_node_idx: None,
            map_hovered_node_idx: None,
            profile_hovered_node_idx: None,
            include_split_node_in_both: true,
            customize_track_names: false,
            part1_name_input: String::new(),
            part2_name_input: String::new(),
            cached_split: None,
            part1_saved_path: None,
            part2_saved_path: None,
            camera: MapCamera::default(),
            tile_manager: TileManager::default(),
            map_layer: MapLayer::OpenStreetMap,
            show_all_nodes: false,
            show_waypoints: true,
            show_elevation_panel: true,
            dark_ui: true,
            fit_pending: false,
            last_map_size: Vec2::new(900.0, 560.0),
            status_banner: None,
        };

        apply_theme(&cc.egui_ctx, app.dark_ui);

        if let Some(path) = initial_file {
            app.load_file(path);
        }
        app
    }

    fn load_file(&mut self, path: PathBuf) {
        match GpxDocument::from_file(&path) {
            Ok(doc) => {
                let summary = doc.summarize();
                self.doc = Some(doc);
                self.summary = Some(summary);
                self.original_path = Some(path.clone());
                self.active_track_idx = 0;
                self.selected_node_idx = None;
                self.map_hovered_node_idx = None;
                self.profile_hovered_node_idx = None;
                self.part1_saved_path = None;
                self.part2_saved_path = None;
                self.cached_split = None;
                self.fit_pending = true;
                self.reset_track_name_inputs();
                self.status_banner = Some((
                    false,
                    format!(
                        "Loaded {} (original file is read-only and will not be modified)",
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("GPX file")
                    ),
                ));
            }
            Err(err) => {
                self.status_banner = Some((true, format!("Failed to open file: {err}")));
            }
        }
    }

    fn reset_track_name_inputs(&mut self) {
        let base = self
            .summary
            .as_ref()
            .and_then(|s| s.tracks.get(self.active_track_idx))
            .and_then(|t| t.name.clone())
            .unwrap_or_else(|| "Track".to_string());
        self.part1_name_input = format!("{base} (Part 1)");
        self.part2_name_input = format!("{base} (Part 2)");
    }

    fn set_selected_node(&mut self, node_idx: Option<usize>) {
        if self.selected_node_idx != node_idx {
            self.selected_node_idx = node_idx;
            self.part1_saved_path = None;
            self.part2_saved_path = None;
            self.recompute_split_preview();
        }
    }

    fn recompute_split_preview(&mut self) {
        let (Some(doc), Some(node_idx)) = (&self.doc, self.selected_node_idx) else {
            self.cached_split = None;
            return;
        };

        let opts = self.current_split_options();
        let res = doc
            .split_track(self.active_track_idx, node_idx, &opts)
            .map_err(|e| e.to_string());
        self.cached_split = Some(res);
    }

    fn current_split_options(&self) -> SplitOptions {
        SplitOptions {
            include_split_node_in_both: self.include_split_node_in_both,
            part1_track_name: self
                .customize_track_names
                .then(|| self.part1_name_input.clone()),
            part2_track_name: self
                .customize_track_names
                .then(|| self.part2_name_input.clone()),
        }
    }

    fn open_file_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open GPX Track File")
            .add_filter("GPX Files", &["gpx", "GPX", "xml"]);
        if let Some(dir) = self.original_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.load_file(path);
        }
    }

    fn suggested_part_filename(&self, part_num: u8) -> String {
        let stem = self
            .original_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("track");
        format!("{stem}_part{part_num}.gpx")
    }

    fn pick_save_path(&self, title: &str, default_name: &str) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(default_name)
            .add_filter("GPX Files", &["gpx"]);
        if let Some(dir) = self.original_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        dialog.save_file()
    }

    fn save_single_part(&mut self, part_num: u8) {
        let Some(Ok(split)) = &self.cached_split else {
            self.status_banner = Some((true, "Select a valid split node first.".to_string()));
            return;
        };

        let title = if part_num == 1 {
            "Save Split Part 1 As..."
        } else {
            "Save Split Part 2 As..."
        };
        let default_name = self.suggested_part_filename(part_num);
        let Some(target_path) = self.pick_save_path(title, &default_name) else {
            return;
        };

        let doc_to_save = if part_num == 1 {
            &split.part1_doc
        } else {
            &split.part2_doc
        };

        match save_gpx_excluding_original(doc_to_save, &target_path, self.original_path.as_deref()) {
            Ok(()) => {
                if part_num == 1 {
                    self.part1_saved_path = Some(target_path.clone());
                } else {
                    self.part2_saved_path = Some(target_path.clone());
                }
                self.status_banner = Some((
                    false,
                    format!("Saved Part {part_num} to {}", target_path.display()),
                ));
            }
            Err(err) => {
                self.status_banner = Some((true, err.to_string()));
            }
        }
    }

    fn save_both_parts(&mut self) {
        let Some(Ok(split)) = &self.cached_split else {
            self.status_banner = Some((true, "Select a valid split node first.".to_string()));
            return;
        };

        let Some(path1) =
            self.pick_save_path("Save Split Part 1 As...", &self.suggested_part_filename(1))
        else {
            return;
        };
        if let Some(orig) = &self.original_path
            && paths_refer_to_same_file(&path1, orig)
        {
            self.status_banner = Some((true, GpxError::WouldOverwriteOriginal.to_string()));
            return;
        }

        let Some(path2) =
            self.pick_save_path("Save Split Part 2 As...", &self.suggested_part_filename(2))
        else {
            return;
        };
        if let Some(orig) = &self.original_path
            && paths_refer_to_same_file(&path2, orig)
        {
            self.status_banner = Some((true, GpxError::WouldOverwriteOriginal.to_string()));
            return;
        }
        if paths_refer_to_same_file(&path1, &path2) {
            self.status_banner = Some((
                true,
                "Part 1 and Part 2 must be saved to separate files.".to_string(),
            ));
            return;
        }

        if let Err(err) =
            save_gpx_excluding_original(&split.part1_doc, &path1, self.original_path.as_deref())
        {
            self.status_banner = Some((true, format!("Failed saving Part 1: {err}")));
            return;
        }
        if let Err(err) =
            save_gpx_excluding_original(&split.part2_doc, &path2, self.original_path.as_deref())
        {
            self.status_banner = Some((true, format!("Part 1 saved, but Part 2 failed: {err}")));
            self.part1_saved_path = Some(path1);
            return;
        }

        self.part1_saved_path = Some(path1.clone());
        self.part2_saved_path = Some(path2.clone());
        self.status_banner = Some((
            false,
            format!(
                "Saved both split files:\n• Part 1: {}\n• Part 2: {}",
                path1.display(),
                path2.display()
            ),
        ));
    }

    fn fit_active_track(&mut self) {
        let Some(summary) = &self.summary else {
            return;
        };
        let bounds = summary
            .tracks
            .get(self.active_track_idx)
            .and_then(|t| t.stats.bounds)
            .or(summary.overall_bounds);
        if let Some(b) = bounds {
            self.camera.fit_bounds(&b, self.last_map_size);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }

        let open_pressed = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O));
        if open_pressed {
            self.open_file_dialog();
            return;
        }

        let Some(summary) = &self.summary else {
            return;
        };
        let Some(trk) = summary.tracks.get(self.active_track_idx) else {
            return;
        };
        if trk.nodes.is_empty() {
            return;
        }

        let (left, right, shift) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.modifiers.shift,
            )
        });
        let step = if shift { 10 } else { 1 };
        let max_idx = trk.nodes.len() - 1;

        if left {
            let next = match self.selected_node_idx {
                Some(idx) => idx.saturating_sub(step),
                None => max_idx / 2,
            };
            self.set_selected_node(Some(next));
        } else if right {
            let next = match self.selected_node_idx {
                Some(idx) => (idx + step).min(max_idx),
                None => max_idx / 2,
            };
            self.set_selected_node(Some(next));
        }
    }
}

impl eframe::App for GpxApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcuts(&ctx);

        // Drag-and-drop .gpx file support
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(path) = dropped.into_iter().next() {
            self.load_file(path);
        }

        // Top toolbar
        egui::Panel::top("top_toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("📂 Open GPX...").clicked() {
                    self.open_file_dialog();
                }

                if let Some(summary) = self.summary.clone()
                    && summary.tracks.len() > 1
                {
                    ui.separator();
                    ui.label("Track:");
                    let current_label = summary
                        .tracks
                        .get(self.active_track_idx)
                        .and_then(|t| t.name.as_deref())
                        .unwrap_or("Unnamed Track");
                    egui::ComboBox::from_id_salt("track_selector")
                        .selected_text(format!(
                            "#{} — {current_label}",
                            self.active_track_idx + 1
                        ))
                        .show_ui(ui, |ui| {
                            for (idx, trk) in summary.tracks.iter().enumerate() {
                                let name = trk.name.as_deref().unwrap_or("Unnamed Track");
                                if ui
                                    .selectable_value(
                                        &mut self.active_track_idx,
                                        idx,
                                        format!("#{} — {name} ({} pts)", idx + 1, trk.nodes.len()),
                                    )
                                    .changed()
                                {
                                    self.selected_node_idx = None;
                                    self.cached_split = None;
                                    self.part1_saved_path = None;
                                    self.part2_saved_path = None;
                                    self.reset_track_name_inputs();
                                    self.fit_pending = true;
                                }
                            }
                        });
                }

                ui.separator();
                ui.label("Map:");
                egui::ComboBox::from_id_salt("map_layer")
                    .selected_text(self.map_layer.label())
                    .show_ui(ui, |ui| {
                        for layer in MapLayer::ALL {
                            if ui
                                .selectable_value(&mut self.map_layer, layer, layer.label())
                                .changed()
                            {
                                self.tile_manager.clear_failed();
                            }
                        }
                    });

                if ui.button("Fit Track").clicked() {
                    self.fit_active_track();
                }
                if ui.button("Zoom +").clicked() {
                    self.camera.zoom = (self.camera.zoom + 1.0).clamp(2.0, 19.0);
                }
                if ui.button("Zoom -").clicked() {
                    self.camera.zoom = (self.camera.zoom - 1.0).clamp(2.0, 19.0);
                }

                ui.separator();
                ui.checkbox(&mut self.show_all_nodes, "All Nodes");
                ui.checkbox(&mut self.show_waypoints, "Waypoints");
                ui.checkbox(&mut self.show_elevation_panel, "Elevation");

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_label = if self.dark_ui { "☀ Light" } else { "🌙 Dark" };
                    if ui.button(theme_label).clicked() {
                        self.dark_ui = !self.dark_ui;
                        apply_theme(&ctx, self.dark_ui);
                    }

                    if let Some(path) = &self.original_path {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("GPX");
                        ui.label(
                            RichText::new(format!("📄 {name} (read-only)"))
                                .small()
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    }
                });
            });
        });

        // Right inspector & split panel
        egui::Panel::right("inspector_panel")
            .resizable(true)
            .default_size(340.0)
            .min_size(290.0)
            .max_size(480.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.draw_inspector_panel(ui);
                    });
            });

        // Bottom elevation profile panel
        self.profile_hovered_node_idx = None;
        if self.show_elevation_panel
            && let Some(summary) = self.summary.clone()
            && let Some(trk) = summary.tracks.get(self.active_track_idx)
        {
            egui::Panel::bottom("elevation_panel")
                .resizable(true)
                .default_size(155.0)
                .min_size(100.0)
                .max_size(300.0)
                .show(ui, |ui| {
                    let interaction = draw_elevation_profile(
                        ui,
                        trk,
                        self.selected_node_idx,
                        self.map_hovered_node_idx,
                        self.dark_ui,
                    );
                    self.profile_hovered_node_idx = interaction.hovered_node_idx;
                    if let Some(new_sel) = interaction.selected_node_idx {
                        self.set_selected_node(Some(new_sel));
                    }
                });
        }

        // Central map panel
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.last_map_size = ui.available_size();
                if self.fit_pending {
                    self.fit_active_track();
                    self.fit_pending = false;
                }

                let render_params = MapRenderParams {
                    summary: self.summary.as_ref(),
                    active_track_idx: self.active_track_idx,
                    selected_node_idx: self.selected_node_idx,
                    external_hovered_node_idx: self.profile_hovered_node_idx,
                    include_split_node_in_both: self.include_split_node_in_both,
                    layer: self.map_layer,
                    show_all_nodes: self.show_all_nodes,
                    show_waypoints: self.show_waypoints,
                    dark_ui: self.dark_ui,
                };

                let interaction =
                    draw_map(ui, &mut self.camera, &mut self.tile_manager, &render_params);
                self.map_hovered_node_idx = interaction.hovered_node_idx;
                if let Some(clicked_idx) = interaction.clicked_node_idx {
                    self.set_selected_node(Some(clicked_idx));
                }

                // Welcome overlay if no file loaded
                if self.doc.is_none() {
                    let map_rect = ui.max_rect();
                    egui::Window::new("welcome_overlay")
                        .title_bar(false)
                        .collapsible(false)
                        .resizable(false)
                        .fixed_pos(map_rect.center() - Vec2::new(190.0, 95.0))
                        .fixed_size(Vec2::new(380.0, 190.0))
                        .show(&ctx, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space(10.0);
                                ui.heading("GPX Track Viewer & Splitter");
                                ui.add_space(8.0);
                                ui.label("Open a .gpx file or drag & drop one onto this window.");
                                ui.label(
                                    RichText::new("Select any track node to split into two separate GPX files without modifying the original.")
                                        .small()
                                        .weak(),
                                );
                                ui.add_space(14.0);
                                if ui
                                    .add_sized([180.0, 34.0], egui::Button::new("📂 Open GPX File..."))
                                    .clicked()
                                {
                                    self.open_file_dialog();
                                }
                            });
                        });
                }
            });
    }
}

impl GpxApp {
    fn draw_inspector_panel(&mut self, ui: &mut egui::Ui) {
        ui.set_max_width(ui.available_width());
        ui.add_space(4.0);

        if let Some((is_err, msg)) = self.status_banner.clone() {
            let (bg, border, text_color) = if is_err {
                (
                    Color32::from_rgba_unmultiplied(127, 29, 29, 210),
                    Color32::from_rgb(239, 68, 68),
                    Color32::from_rgb(254, 202, 202),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(20, 83, 45, 200),
                    Color32::from_rgb(34, 197, 94),
                    Color32::from_rgb(187, 247, 208),
                )
            };
            let mut dismiss = false;
            egui::Frame::NONE
                .fill(bg)
                .stroke(Stroke::new(1.0, border))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let header = if is_err { "⚠ Error" } else { "✓ Status" };
                        ui.label(RichText::new(header).small().strong().color(text_color));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✕").on_hover_text("Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                    ui.add(
                        egui::Label::new(RichText::new(&msg).small().color(text_color)).wrap(),
                    );
                });
            if dismiss {
                self.status_banner = None;
            }
            ui.add_space(6.0);
        }

        let Some(summary) = self.summary.clone() else {
            ui.heading("Inspector");
            ui.label(RichText::new("No GPX file loaded.").weak());
            return;
        };

        // File & Preserved Data card
        egui::CollapsingHeader::new(RichText::new("📁 File & Duplicated Data").strong())
            .default_open(true)
            .show(ui, |ui| {
                if let Some(path) = &self.original_path {
                    ui.add(
                        egui::Label::new(
                            RichText::new(path.display().to_string()).small().weak(),
                        )
                        .wrap(),
                    );
                }
                if let Some(meta) = &summary.metadata {
                    if let Some(name) = &meta.name {
                        ui.add(egui::Label::new(format!("Title: {name}")).wrap());
                    }
                    if let Some(author) = &meta.author {
                        ui.add(egui::Label::new(format!("Author: {author}")).wrap());
                    }
                }
                let other_tracks = summary.other_data.total_track_count.saturating_sub(1);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Duplicated to both files: {} metadata, {} waypoint(s), {} route(s), {} other track(s){}",
                            if summary.other_data.has_metadata { "Yes" } else { "No" },
                            summary.other_data.waypoint_count,
                            summary.other_data.route_count,
                            other_tracks,
                            if summary.other_data.has_top_extensions {
                                ", top-level extensions"
                            } else {
                                ""
                            }
                        ))
                        .small()
                        .weak(),
                    )
                    .wrap(),
                );
            });

        ui.add_space(4.0);

        let Some(trk) = summary.tracks.get(self.active_track_idx).cloned() else {
            ui.label(RichText::new("This GPX file contains no <trk> tracks.").color(Color32::YELLOW));
            return;
        };

        // Track stats card
        egui::CollapsingHeader::new(RichText::new("📊 Track Statistics").strong())
            .default_open(true)
            .show(ui, |ui| {
                draw_stats_grid(ui, &trk.stats);
            });

        ui.add_space(4.0);

        // Node selection card
        egui::CollapsingHeader::new(RichText::new("📍 Node Selection").strong())
            .default_open(true)
            .show(ui, |ui| {
                if trk.nodes.is_empty() {
                    ui.label("Track has no <trkpt> points.");
                    return;
                }

                ui.label(
                    RichText::new("Click the track on the map, click the elevation chart, or use ◀ / ▶ (Left/Right keys).")
                        .small()
                        .weak(),
                );
                ui.add_space(4.0);

                let max_idx = trk.nodes.len() - 1;
                let mut slider_val = self.selected_node_idx.unwrap_or(max_idx / 2) + 1;
                ui.horizontal(|ui| {
                    if ui.button("◀ -10").clicked() {
                        let cur = self.selected_node_idx.unwrap_or(max_idx / 2);
                        self.set_selected_node(Some(cur.saturating_sub(10)));
                    }
                    if ui.button("◀ Prev").clicked() {
                        let cur = self.selected_node_idx.unwrap_or(max_idx / 2);
                        self.set_selected_node(Some(cur.saturating_sub(1)));
                    }
                    if ui.button("Next ▶").clicked() {
                        let cur = self.selected_node_idx.unwrap_or(max_idx / 2);
                        self.set_selected_node(Some((cur + 1).min(max_idx)));
                    }
                    if ui.button("+10 ▶").clicked() {
                        let cur = self.selected_node_idx.unwrap_or(max_idx / 2);
                        self.set_selected_node(Some((cur + 10).min(max_idx)));
                    }
                });

                let slider = egui::Slider::new(&mut slider_val, 1..=trk.nodes.len())
                    .text(format!("/ {}", trk.nodes.len()));
                if ui.add(slider).changed() {
                    self.set_selected_node(Some(slider_val - 1));
                }

                if let Some(sel_idx) = self.selected_node_idx
                    && let Some(node) = trk.nodes.get(sel_idx)
                {
                    ui.add_space(4.0);
                    egui::Grid::new("node_details_grid")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            ui.label("Node Index:");
                            ui.label(
                                RichText::new(format!(
                                    "#{} (Seg {}, Pt {})",
                                    node.global_index + 1,
                                    node.seg_index + 1,
                                    node.point_index_in_seg + 1
                                ))
                                .strong(),
                            );
                            ui.end_row();

                            ui.label("Coordinates:");
                            ui.label(format!("{:.6}, {:.6}", node.lat, node.lon));
                            ui.end_row();

                            ui.label("Distance:");
                            ui.label(format!("{:.3} km", node.cum_distance_m / 1000.0));
                            ui.end_row();

                            ui.label("Elevation:");
                            ui.label(
                                node.ele
                                    .map_or_else(|| "n/a".to_string(), |e| format!("{e:.1} m")),
                            );
                            ui.end_row();

                            ui.label("Time:");
                            ui.label(node.time_raw.as_deref().unwrap_or("n/a"));
                            ui.end_row();
                        });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Center Map on Node").clicked() {
                            self.camera.center_on(node.lat, node.lon);
                        }
                        if ui.button("Clear Selection").clicked() {
                            self.set_selected_node(None);
                        }
                    });
                } else {
                    ui.label(RichText::new("No node selected yet.").weak());
                }
            });

        ui.add_space(4.0);

        // Split & Save card
        egui::CollapsingHeader::new(RichText::new("✂ Split & Save Separately").strong())
            .default_open(true)
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut self.include_split_node_in_both,
                        "Include split node in both files (no gap)",
                    )
                    .changed()
                {
                    self.part1_saved_path = None;
                    self.part2_saved_path = None;
                    self.recompute_split_preview();
                }

                if ui
                    .checkbox(&mut self.customize_track_names, "Customize Part 1 / Part 2 <name>")
                    .changed()
                {
                    self.part1_saved_path = None;
                    self.part2_saved_path = None;
                    self.recompute_split_preview();
                }

                if self.customize_track_names {
                    ui.horizontal(|ui| {
                        ui.label("Part 1:");
                        if ui.text_edit_singleline(&mut self.part1_name_input).changed() {
                            self.part1_saved_path = None;
                            self.recompute_split_preview();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Part 2:");
                        if ui.text_edit_singleline(&mut self.part2_name_input).changed() {
                            self.part2_saved_path = None;
                            self.recompute_split_preview();
                        }
                    });
                }

                ui.add_space(6.0);

                match &self.cached_split {
                    None => {
                        ui.label(
                            RichText::new("Select an interior node on the track to preview and save the split.")
                                .weak(),
                        );
                    }
                    Some(Err(reason)) => {
                        ui.label(
                            RichText::new(reason).color(Color32::from_rgb(248, 113, 113)),
                        );
                    }
                    Some(Ok(split)) => {
                        let p1_stats = split.part1_stats.clone();
                        let p2_stats = split.part2_stats.clone();

                        draw_part_preview_card(
                            ui,
                            "Part 1 (Blue)",
                            Color32::from_rgb(14, 165, 233),
                            &p1_stats,
                            self.part1_saved_path.as_deref(),
                        );
                        ui.add_space(4.0);
                        draw_part_preview_card(
                            ui,
                            "Part 2 (Orange)",
                            Color32::from_rgb(249, 115, 22),
                            &p2_stats,
                            self.part2_saved_path.as_deref(),
                        );

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("💾 Save Part 1...").clicked() {
                                self.save_single_part(1);
                            }
                            if ui.button("💾 Save Part 2...").clicked() {
                                self.save_single_part(2);
                            }
                        });
                        ui.add_space(4.0);
                        if ui
                            .add_sized(
                                [ui.available_width(), 30.0],
                                egui::Button::new("💾 Save Both Parts Separately..."),
                            )
                            .clicked()
                        {
                            self.save_both_parts();
                        }
                    }
                }
            });
    }
}

fn draw_part_preview_card(
    ui: &mut egui::Ui,
    title: &str,
    accent: Color32,
    stats: &TrackStats,
    saved_path: Option<&Path>,
) {
    egui::Frame::NONE
        .stroke(Stroke::new(1.2, accent))
        .corner_radius(5.0)
        .inner_margin(7.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong().color(accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!(
                        "{} pts  |  {:.2} km",
                        stats.point_count,
                        stats.distance_m / 1000.0
                    ));
                });
            });
            if let Some(gain) = stats.ele_gain_m {
                let loss = stats.ele_loss_m.unwrap_or(0.0);
                ui.label(
                    RichText::new(format!("Elevation: +{gain:.0} m / -{loss:.0} m"))
                        .small()
                        .weak(),
                );
            }
            if let Some(path) = saved_path {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("✓ Saved: {}", path.display()))
                            .small()
                            .color(Color32::from_rgb(74, 222, 128)),
                    )
                    .wrap(),
                );
            }
        });
}

fn draw_stats_grid(ui: &mut egui::Ui, stats: &TrackStats) {
    egui::Grid::new("track_stats_grid")
        .num_columns(2)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            ui.label("Points / Segments:");
            ui.label(format!("{} pts / {} seg(s)", stats.point_count, stats.segment_count));
            ui.end_row();

            ui.label("Total Distance:");
            ui.label(format!("{:.3} km", stats.distance_m / 1000.0));
            ui.end_row();

            if let (Some(mn), Some(mx)) = (stats.min_ele_m, stats.max_ele_m) {
                ui.label("Elevation Range:");
                ui.label(format!("{mn:.0} m – {mx:.0} m"));
                ui.end_row();
            }

            if let (Some(gain), Some(loss)) = (stats.ele_gain_m, stats.ele_loss_m) {
                ui.label("Elevation +/-:");
                ui.label(format!("+{gain:.0} m / -{loss:.0} m"));
                ui.end_row();
            }

            if let Some(secs) = stats.duration_secs {
                ui.label("Duration:");
                ui.label(format_duration(secs));
                ui.end_row();
            }

            if let Some(start) = stats.start_time {
                ui.label("Start (UTC):");
                ui.label(start.format("%Y-%m-%d %H:%M:%S").to_string());
                ui.end_row();
            }
        });
}

fn format_duration(total_secs: i64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else {
        format!("{m}m {s:02}s")
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    if dark {
        ctx.set_visuals(egui::Visuals::dark());
    } else {
        ctx.set_visuals(egui::Visuals::light());
    }
}


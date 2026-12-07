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

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};

use crate::gpx_doc::TrackSummary;

#[allow(dead_code)]
pub struct ProfileInteraction {
    pub selected_node_idx: Option<usize>,
    pub hovered_node_idx: Option<usize>,
}

pub fn draw_elevation_profile(
    ui: &mut egui::Ui,
    trk: &TrackSummary,
    selected_node_idx: Option<usize>,
    external_hovered_node_idx: Option<usize>,
    dark_ui: bool,
) -> ProfileInteraction {
    let available = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(available, Sense::click_and_drag());
    let painter = ui.painter_at(available);

    let bg = if dark_ui {
        Color32::from_rgb(22, 26, 33)
    } else {
        Color32::from_rgb(245, 247, 250)
    };
    let border = if dark_ui {
        Color32::from_rgb(51, 65, 85)
    } else {
        Color32::from_rgb(203, 213, 225)
    };
    let text_muted = if dark_ui {
        Color32::from_rgb(148, 163, 184)
    } else {
        Color32::from_rgb(71, 85, 105)
    };

    painter.rect_filled(available, 4.0, bg);
    painter.rect_stroke(available, 4.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);

    if trk.nodes.is_empty() {
        painter.text(
            available.center(),
            egui::Align2::CENTER_CENTER,
            "No track points to display",
            egui::FontId::proportional(13.0),
            text_muted,
        );
        return ProfileInteraction {
            selected_node_idx: None,
            hovered_node_idx: None,
        };
    }

    let plot_rect = Rect::from_min_max(
        Pos2::new(available.left() + 52.0, available.top() + 14.0),
        Pos2::new(available.right() - 16.0, available.bottom() - 24.0),
    );
    if plot_rect.width() < 40.0 || plot_rect.height() < 24.0 {
        return ProfileInteraction {
            selected_node_idx: None,
            hovered_node_idx: None,
        };
    }

    let total_dist = trk.stats.distance_m.max(1.0);
    let has_ele = trk.nodes.iter().any(|n| n.ele.is_some());

    let (min_ele, max_ele) = match (trk.stats.min_ele_m, trk.stats.max_ele_m) {
        (Some(mn), Some(mx)) if (mx - mn).abs() > 1.0 => {
            let pad = (mx - mn) * 0.08;
            (mn - pad, mx + pad)
        }
        (Some(mn), Some(_)) => (mn - 10.0, mn + 10.0),
        _ => (0.0, 100.0),
    };
    let ele_span = (max_ele - min_ele).max(1.0);

    let x_for_node = |dist_m: f64, idx: usize| -> f32 {
        let frac = if trk.stats.distance_m > 0.0 {
            dist_m / total_dist
        } else if trk.nodes.len() > 1 {
            idx as f64 / (trk.nodes.len() - 1) as f64
        } else {
            0.0
        };
        plot_rect.left() + (frac as f32) * plot_rect.width()
    };

    let y_for_ele = |ele: f64| -> f32 {
        let frac = ((ele - min_ele) / ele_span).clamp(0.0, 1.0);
        plot_rect.bottom() - (frac as f32) * plot_rect.height()
    };

    // Grid lines
    let grid_color = if dark_ui {
        Color32::from_rgba_unmultiplied(255, 255, 255, 22)
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 22)
    };
    for step in 0..=3 {
        let frac = step as f32 / 3.0;
        let y = plot_rect.bottom() - frac * plot_rect.height();
        painter.line_segment(
            [Pos2::new(plot_rect.left(), y), Pos2::new(plot_rect.right(), y)],
            Stroke::new(1.0, grid_color),
        );
        if has_ele {
            let ele_val = min_ele + (frac as f64) * ele_span;
            painter.text(
                Pos2::new(plot_rect.left() - 6.0, y),
                egui::Align2::RIGHT_CENTER,
                format!("{ele_val:.0}m"),
                egui::FontId::proportional(10.0),
                text_muted,
            );
        }
    }

    // Distance axis labels
    let dist_ticks = 4;
    for i in 0..=dist_ticks {
        let frac = i as f32 / dist_ticks as f32;
        let x = plot_rect.left() + frac * plot_rect.width();
        let km = (total_dist / 1000.0) * frac as f64;
        painter.text(
            Pos2::new(x, plot_rect.bottom() + 4.0),
            if i == 0 {
                egui::Align2::LEFT_TOP
            } else if i == dist_ticks {
                egui::Align2::RIGHT_TOP
            } else {
                egui::Align2::CENTER_TOP
            },
            format!("{km:.1} km"),
            egui::FontId::proportional(10.0),
            text_muted,
        );
    }

    if has_ele {
        let part1_stroke = Color32::from_rgb(14, 165, 233);
        let part2_stroke = Color32::from_rgb(249, 115, 22);
        let part1_fill = Color32::from_rgba_unmultiplied(14, 165, 233, 55);
        let part2_fill = Color32::from_rgba_unmultiplied(249, 115, 22, 55);

        let mut pts_p1: Vec<Pos2> = Vec::new();
        let mut pts_p2: Vec<Pos2> = Vec::new();

        for node in &trk.nodes {
            let Some(ele) = node.ele else { continue };
            let pt = Pos2::new(x_for_node(node.cum_distance_m, node.global_index), y_for_ele(ele));
            match selected_node_idx {
                Some(s) if node.global_index < s => pts_p1.push(pt),
                Some(s) if node.global_index == s => {
                    pts_p1.push(pt);
                    pts_p2.push(pt);
                }
                Some(_) => pts_p2.push(pt),
                None => pts_p1.push(pt),
            }
        }

        draw_filled_profile(&painter, plot_rect.bottom(), &pts_p1, part1_stroke, part1_fill);
        draw_filled_profile(&painter, plot_rect.bottom(), &pts_p2, part2_stroke, part2_fill);
    } else {
        // Fallback horizontal distance bar when no <ele> is present
        let mid_y = plot_rect.center().y;
        if let Some(s) = selected_node_idx {
            let split_x = x_for_node(trk.nodes[s].cum_distance_m, s);
            painter.line_segment(
                [Pos2::new(plot_rect.left(), mid_y), Pos2::new(split_x, mid_y)],
                Stroke::new(4.0, Color32::from_rgb(14, 165, 233)),
            );
            painter.line_segment(
                [Pos2::new(split_x, mid_y), Pos2::new(plot_rect.right(), mid_y)],
                Stroke::new(4.0, Color32::from_rgb(249, 115, 22)),
            );
        } else {
            painter.line_segment(
                [Pos2::new(plot_rect.left(), mid_y), Pos2::new(plot_rect.right(), mid_y)],
                Stroke::new(4.0, Color32::from_rgb(14, 165, 233)),
            );
        }
        painter.text(
            Pos2::new(plot_rect.center().x, mid_y - 16.0),
            egui::Align2::CENTER_CENTER,
            "No <ele> elevation data in GPX — click or drag along bar to scrub nodes",
            egui::FontId::proportional(11.5),
            text_muted,
        );
    }

    // Selected node marker
    if let Some(s_idx) = selected_node_idx
        && let Some(node) = trk.nodes.get(s_idx)
    {
        let sx = x_for_node(node.cum_distance_m, node.global_index);
        let amber = Color32::from_rgb(250, 204, 21);
        painter.line_segment(
            [Pos2::new(sx, plot_rect.top()), Pos2::new(sx, plot_rect.bottom())],
            Stroke::new(2.0, amber),
        );
        if let Some(ele) = node.ele {
            let sy = y_for_ele(ele);
            painter.circle_filled(Pos2::new(sx, sy), 5.0, Color32::from_rgb(15, 23, 42));
            painter.circle_filled(Pos2::new(sx, sy), 3.5, amber);
        }
    }

    // Pointer interaction
    let mut hovered_node_idx = None;
    let mut new_selected = None;

    if let Some(pos) = response.hover_pos()
        && available.contains(pos)
    {
        let frac = ((pos.x - plot_rect.left()) / plot_rect.width()).clamp(0.0, 1.0) as f64;
        let idx = find_node_by_fraction(trk, frac);
        hovered_node_idx = Some(idx);

        if response.clicked() || response.dragged_by(egui::PointerButton::Primary) {
            new_selected = Some(idx);
        }
    }

    let display_hover = hovered_node_idx.or(external_hovered_node_idx);
    if let Some(idx) = display_hover
        && let Some(node) = trk.nodes.get(idx)
    {
        let hx = x_for_node(node.cum_distance_m, node.global_index);
        painter.line_segment(
            [Pos2::new(hx, plot_rect.top()), Pos2::new(hx, plot_rect.bottom())],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 110)),
        );
        if has_ele && let Some(ele) = node.ele {
            painter.circle_filled(Pos2::new(hx, y_for_ele(ele)), 3.5, Color32::WHITE);
        }
        let ele_str = node
            .ele
            .map_or_else(|| "n/a".to_string(), |e| format!("{e:.1} m"));
        let label = format!(
            "#{} | {:.2} km | Ele: {ele_str}",
            node.global_index + 1,
            node.cum_distance_m / 1000.0
        );
        let galley =
            painter.layout_no_wrap(label, egui::FontId::proportional(11.0), Color32::WHITE);
        let pad = Vec2::new(6.0, 3.0);
        let box_sz = galley.size() + pad * 2.0;
        let tx = (hx + 8.0).min(available.right() - box_sz.x - 6.0);
        let ty = available.top() + 4.0;
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(tx, ty), box_sz),
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(15, 23, 42, 220),
        );
        painter.galley(Pos2::new(tx + pad.x, ty + pad.y), galley, Color32::WHITE);
    }

    ProfileInteraction {
        selected_node_idx: new_selected,
        hovered_node_idx,
    }
}

fn draw_filled_profile(
    painter: &egui::Painter,
    bottom_y: f32,
    pts: &[Pos2],
    stroke: Color32,
    fill: Color32,
) {
    if pts.len() < 2 {
        return;
    }
    // Downsample slightly only for fill quads if very dense, keeping line crisp
    let step = (pts.len() / 600).max(1);
    let mut sampled: Vec<Pos2> = pts.iter().step_by(step).copied().collect();
    if sampled.last() != pts.last() {
        sampled.push(*pts.last().unwrap());
    }
    for win in sampled.windows(2) {
        let a = win[0];
        let b = win[1];
        let poly = vec![
            a,
            b,
            Pos2::new(b.x, bottom_y),
            Pos2::new(a.x, bottom_y),
        ];
        painter.add(egui::Shape::convex_polygon(poly, fill, Stroke::NONE));
    }
    painter.add(egui::Shape::line(sampled, Stroke::new(2.0, stroke)));
}

fn find_node_by_fraction(trk: &TrackSummary, frac: f64) -> usize {
    if trk.nodes.len() <= 1 {
        return 0;
    }
    if trk.stats.distance_m > 0.0 {
        let target_dist = frac * trk.stats.distance_m;
        let idx = trk
            .nodes
            .partition_point(|n| n.cum_distance_m < target_dist);
        if idx == 0 {
            return 0;
        }
        if idx >= trk.nodes.len() {
            return trk.nodes.len() - 1;
        }
        let d_prev = (target_dist - trk.nodes[idx - 1].cum_distance_m).abs();
        let d_curr = (trk.nodes[idx].cum_distance_m - target_dist).abs();
        if d_prev <= d_curr { idx - 1 } else { idx }
    } else {
        ((frac * (trk.nodes.len() - 1) as f64).round() as usize).min(trk.nodes.len() - 1)
    }
}


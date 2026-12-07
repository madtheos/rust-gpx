#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod gpx_doc;
mod map_view;
mod profile_chart;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result<()> {
    // Install ring crypto provider for rustls (used by ureq for HTTPS map tiles)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("rust-gpx — GPX Track Viewer & Splitter")
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([820.0, 540.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "rust-gpx",
        native_options,
        Box::new(|cc| Ok(Box::new(app::GpxApp::new(cc, initial_file)))),
    )
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod export;
mod media;
mod sequences;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let mut shot: Option<PathBuf> = None;
    let mut open: Option<PathBuf> = None;
    // `--mark 2.5-6` pre-marks a sequence (seconds), for trying things out.
    let mut marks: Vec<(f64, f64)> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--screenshot" {
            shot = args.next().map(PathBuf::from);
        } else if a == "--mark" {
            if let Some((x, y)) = args.next().as_deref().and_then(|m| m.split_once('-')) {
                if let (Ok(x), Ok(y)) = (x.parse(), y.parse()) {
                    marks.push((x, y));
                }
            }
        } else if !a.starts_with("--") {
            open = Some(PathBuf::from(a));
        }
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Cutlist")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 620.0])
        .with_drag_and_drop(true);
    // the icon build.rs drew (a cleaver chopping film off a reel)
    if let Ok(img) = image::load_from_memory(include_bytes!(concat!(env!("OUT_DIR"), "/icon.png"))) {
        let img = img.to_rgba8();
        let (width, height) = img.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: img.into_raw(), width, height });
    }
    if shot.is_some() {
        // Don't take focus from whatever the person is doing; on Windows also sit behind.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if shot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    eframe::run_native(
        "Cutlist",
        options,
        Box::new(move |cc| Ok(Box::new(app::CutApp::new(cc, open, marks, shot)))),
    )
}

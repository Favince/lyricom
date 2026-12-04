#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use eframe::egui;

fn main() -> eframe::Result {
    let args = app::Args::parse();
    let mut viewport =
        egui::ViewportBuilder::default().with_inner_size([1500.0, 950.0]).with_min_inner_size([1100.0, 720.0]).with_title("Lyricom");
    if let Some(icon) = app::icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("Lyricom", options, Box::new(|cc| Ok(Box::new(app::App::new(cc, args)))))
}

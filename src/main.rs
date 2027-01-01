#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod fonts;
mod model;
mod pdf_edit;
mod pdf_render;
mod win_print;

use app::PdfEditorApp;
use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 840.0])
            .with_min_inner_size([900.0, 580.0])
            .with_drag_and_drop(true)
            .with_title("Editor PDF Rust"),
        ..Default::default()
    };

    eframe::run_native(
        "Editor PDF Rust",
        options,
        Box::new(|cc| Ok(Box::new(PdfEditorApp::new(cc)))),
    )
}

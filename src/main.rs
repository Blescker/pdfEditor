#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod componentes;
mod fonts;
mod iconos;
mod model;
mod pdf_edit;
mod pdf_render;
mod tema;
mod win_print;

use app::PdfEditorApp;
use eframe::egui;

fn main() -> eframe::Result {
    let icono = eframe::icon_data::from_png_bytes(include_bytes!(
        "../assets/icono-app/png/icono-256.png"
    ))
    .unwrap_or_default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 760.0])
            .with_min_inner_size([900.0, 580.0])
            .with_drag_and_drop(true)
            .with_decorations(false)
            .with_icon(icono)
            .with_title("Editor PDF"),
        centered: true,
        // Solo se guarda el tema, no la posición de la ventana.
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Editor PDF Rust",
        options,
        Box::new(|cc| Ok(Box::new(PdfEditorApp::new(cc)))),
    )
}

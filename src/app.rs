mod ventana;

use crate::componentes as c;
use crate::fonts::{
    curated_ui_fonts, egui_font_id, ensure_egui_font_registered, register_egui_fonts,
};
use crate::iconos::Icono;
use crate::model::{
    CoverMode, DetectedTextLine, EditorSnapshot, FontChoice, FormField, FormFieldKind,
    OverlayItem, OverlayKind, StandardPdfFont, TextAlign, ToolMode, wrap_text_lines,
};
use crate::pdf_edit::{
    apply_edits_to_bytes, create_sample_pdf, extract_form_fields, save_pdf_file,
};
use crate::pdf_render::PdfRenderer;
use crate::tema::{self, Paleta, PreferenciaTema};
use crate::win_print::print_pdf_bytes;
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Key, Margin, Modifiers, Pos2,
    Rect, RichText, ScrollArea, Sense, Shadow, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use hayro::kurbo::Affine;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
enum DragAction {
    MoveOverlay {
        id: u64,
        start_x: f32,
        start_y: f32,
        pointer_start: Pos2,
    },
    ResizeOverlay {
        id: u64,
        handle: ResizeHandle,
        orig_rect: [f32; 4],
        pointer_start: Pos2,
    },
    CreateBox {
        kind: OverlayKind,
        start_pdf: Pos2,
        current_pdf: Pos2,
    },
    SelectCopyRect {
        start_pdf: Pos2,
        current_pdf: Pos2,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftTab {
    FormFields,
    Overlays,
    Search,
}

struct CachedPageTexture {
    key: (u64, usize, u32),
    texture: TextureHandle,
}

/// Clave del tema elegido en el almacenamiento de eframe.
const CLAVE_TEMA: &str = "tema";

pub struct PdfEditorApp {
    file_path: Option<PathBuf>,
    pdf_bytes: Vec<u8>,
    renderer: Option<PdfRenderer>,
    page_transforms: Vec<Affine>,
    page_count: usize,
    current_page: usize,
    zoom: f32,

    doc_revision: u64,
    page_texture: Option<CachedPageTexture>,
    detected_lines_cache: HashMap<usize, Vec<DetectedTextLine>>,

    form_fields: Vec<FormField>,
    overlays: Vec<OverlayItem>,
    next_overlay_id: u64,

    tool: ToolMode,
    left_tab: LeftTab,
    selected_overlay_id: Option<u64>,
    selected_field_idx: Option<usize>,
    inline_edit_overlay_id: Option<u64>,
    inline_edit_field_idx: Option<usize>,
    request_inline_focus: bool,

    copy_selection_rect: Option<[f32; 4]>,
    copied_text_preview: String,

    drag_action: Option<DragAction>,
    available_fonts: Vec<FontChoice>,
    default_font: FontChoice,
    default_font_size: f32,
    default_text_color: [u8; 3],
    default_text_alpha: f32,
    default_whiteout_bg: bool,

    search_query: String,
    replace_query: String,
    field_filter: String,

    undo_stack: Vec<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
    dirty: bool,
    status_msg: String,
    error_msg: Option<String>,

    pref_tema: PreferenciaTema,
    inspector_open: bool,
    narrow_window: bool,
    focus_search: bool,
}

impl PdfEditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        register_egui_fonts(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        tema::instalar(&cc.egui_ctx);
        let pref_tema = cc
            .storage
            .and_then(|s| s.get_string(CLAVE_TEMA))
            .map(|t| PreferenciaTema::desde_texto(&t))
            .unwrap_or_default();
        tema::aplicar_preferencia(&cc.egui_ctx, pref_tema);
        let available_fonts = curated_ui_fonts();
        let default_font = available_fonts
            .iter()
            .find(|f| matches!(f, FontChoice::System { postscript_name, .. } if postscript_name.eq_ignore_ascii_case("ArialMT")))
            .cloned()
            .unwrap_or(FontChoice::Standard(StandardPdfFont::Helvetica));

        Self {
            file_path: None,
            pdf_bytes: Vec::new(),
            renderer: None,
            page_transforms: Vec::new(),
            page_count: 0,
            current_page: 0,
            zoom: 1.25,
            doc_revision: 0,
            page_texture: None,
            detected_lines_cache: HashMap::new(),
            form_fields: Vec::new(),
            overlays: Vec::new(),
            next_overlay_id: 1,
            tool: ToolMode::Select,
            left_tab: LeftTab::FormFields,
            selected_overlay_id: None,
            selected_field_idx: None,
            inline_edit_overlay_id: None,
            inline_edit_field_idx: None,
            request_inline_focus: false,
            copy_selection_rect: None,
            copied_text_preview: String::new(),
            drag_action: None,
            available_fonts,
            default_font,
            default_font_size: 11.0,
            default_text_color: [0, 0, 0],
            default_text_alpha: 1.0,
            default_whiteout_bg: true,
            search_query: String::new(),
            replace_query: String::new(),
            field_filter: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
            status_msg: "Abre un archivo PDF o arrastra uno a la ventana.".to_string(),
            error_msg: None,
            pref_tema,
            inspector_open: true,
            narrow_window: false,
            focus_search: false,
        }
    }

    fn open_pdf_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Documentos PDF", &["pdf", "PDF"])
            .pick_file()
        {
            self.load_pdf_from_path(path);
        }
    }

    fn load_pdf_from_path(&mut self, path: PathBuf) {
        match std::fs::read(&path) {
            Ok(bytes) => {
                if let Err(err) = self.load_pdf_bytes(bytes, Some(path.clone()), true) {
                    self.error_msg = Some(format!("Error abriendo PDF: {err}"));
                } else {
                    self.status_msg = format!("Abierto: {}", path.display());
                    self.error_msg = None;
                }
            }
            Err(err) => {
                self.error_msg = Some(format!("No se pudo leer el archivo: {err}"));
            }
        }
    }

    fn load_pdf_bytes(
        &mut self,
        bytes: Vec<u8>,
        path: Option<PathBuf>,
        reset_edits: bool,
    ) -> anyhow::Result<()> {
        let renderer = PdfRenderer::from_bytes(bytes.clone())?;
        let page_count = renderer.page_count();
        let mut page_transforms = Vec::with_capacity(page_count);
        for idx in 0..page_count {
            page_transforms.push(
                renderer
                    .pdf_to_visual_transform(idx)
                    .unwrap_or(Affine::IDENTITY),
            );
        }

        let form_fields = extract_form_fields(&bytes, &page_transforms).unwrap_or_default();

        self.pdf_bytes = bytes;
        self.file_path = path;
        self.renderer = Some(renderer);
        self.page_transforms = page_transforms;
        self.page_count = page_count;
        self.form_fields = form_fields;
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.page_texture = None;
        self.detected_lines_cache.clear();
        self.copy_selection_rect = None;
        self.copied_text_preview.clear();

        if reset_edits {
            self.current_page = 0;
            self.overlays.clear();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.selected_overlay_id = None;
            self.selected_field_idx = None;
            self.inline_edit_overlay_id = None;
            self.inline_edit_field_idx = None;
            self.dirty = false;
            self.tool = if self.form_fields.is_empty() {
                ToolMode::EditExistingText
            } else {
                ToolMode::Select
            };
        } else {
            self.current_page = self.current_page.min(page_count.saturating_sub(1));
        }

        Ok(())
    }

    fn save_pdf(&mut self, save_as: bool) {
        if self.renderer.is_none() {
            return;
        }
        let target_path = if save_as || self.file_path.is_none() {
            let default_name = self
                .file_path
                .as_ref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .map(|s| format!("{s}_editado.pdf"))
                .unwrap_or_else(|| "documento_editado.pdf".to_string());

            rfd::FileDialog::new()
                .set_file_name(&default_name)
                .add_filter("Documentos PDF", &["pdf"])
                .save_file()
        } else {
            self.file_path.clone()
        };

        let Some(path) = target_path else {
            return;
        };

        match save_pdf_file(
            &path,
            &self.pdf_bytes,
            &self.form_fields,
            &self.overlays,
            &self.page_transforms,
        ) {
            Ok(saved_bytes) => {
                if let Err(err) = self.load_pdf_bytes(saved_bytes, Some(path.clone()), false) {
                    self.error_msg = Some(format!("Guardado pero error al recargar vista: {err}"));
                } else {
                    self.overlays.clear();
                    self.undo_stack.clear();
                    self.redo_stack.clear();
                    self.selected_overlay_id = None;
                    self.inline_edit_overlay_id = None;
                    self.inline_edit_field_idx = None;
                    self.dirty = false;
                    self.error_msg = None;
                    self.status_msg = format!("PDF guardado correctamente en {}", path.display());
                }
            }
            Err(err) => {
                self.error_msg = Some(format!("Error al guardar PDF: {err}"));
            }
        }
    }

    fn print_current_document(&mut self) {
        if self.renderer.is_none() {
            return;
        }

        let print_bytes = match apply_edits_to_bytes(
            &self.pdf_bytes,
            &self.form_fields,
            &self.overlays,
            &self.page_transforms,
        ) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.error_msg = Some(format!("Error preparando PDF para imprimir: {err}"));
                return;
            }
        };

        let title = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Documento PDF");

        match print_pdf_bytes(print_bytes, self.current_page, title) {
            Ok(msg) => {
                self.error_msg = None;
                self.status_msg = msg;
            }
            Err(err) => {
                self.error_msg = Some(format!("Error al imprimir: {err}"));
            }
        }
    }

    fn create_and_open_sample(&mut self) {
        let temp_path = std::env::temp_dir().join("editor_pdf_muestra.pdf");
        if let Err(err) = create_sample_pdf(&temp_path) {
            self.error_msg = Some(format!("No se pudo crear muestra: {err}"));
            return;
        }
        self.load_pdf_from_path(temp_path);
        self.file_path = None;
        self.status_msg =
            "PDF de muestra creado. Prueba editar 'M3' sin mover '26 / 25'.".to_string();
    }

    fn snapshot(&self) -> EditorSnapshot {
        EditorSnapshot {
            overlays: self.overlays.clone(),
            form_values: self.form_fields.iter().map(|f| f.value.clone()).collect(),
        }
    }

    fn push_undo(&mut self) {
        let snap = self.snapshot();
        self.undo_stack.push(snap);
        if self.undo_stack.len() > 60 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.dirty = true;
    }

    fn undo(&mut self) {
        let Some(prev) = self.undo_stack.pop() else {
            return;
        };
        let curr = self.snapshot();
        self.redo_stack.push(curr);
        self.restore_snapshot(prev);
        self.status_msg = "Deshecho".to_string();
    }

    fn redo(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        let curr = self.snapshot();
        self.undo_stack.push(curr);
        self.restore_snapshot(next);
        self.status_msg = "Rehecho".to_string();
    }

    fn restore_snapshot(&mut self, snap: EditorSnapshot) {
        self.overlays = snap.overlays;
        for (idx, val) in snap.form_values.into_iter().enumerate() {
            if let Some(field) = self.form_fields.get_mut(idx) {
                field.value = val;
            }
        }
        if let Some(sel) = self.selected_overlay_id
            && !self.overlays.iter().any(|o| o.id == sel)
        {
            self.selected_overlay_id = None;
            self.inline_edit_overlay_id = None;
        }
        self.dirty = true;
    }

    fn ensure_detected_lines(&mut self, page_index: usize) -> &[DetectedTextLine] {
        if !self.detected_lines_cache.contains_key(&page_index) {
            let lines = self
                .renderer
                .as_ref()
                .map(|r| r.extract_text_lines(page_index))
                .unwrap_or_default();
            self.detected_lines_cache.insert(page_index, lines);
        }
        self.detected_lines_cache
            .get(&page_index)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    fn get_or_render_page_texture(
        &mut self,
        ctx: &egui::Context,
        page_index: usize,
        pixels_per_point: f32,
    ) -> Option<&TextureHandle> {
        let target_scale = (self.zoom * pixels_per_point).clamp(0.5, 3.5);
        let scale_key = (target_scale * 20.0).round() as u32;
        let desired_key = (self.doc_revision, page_index, scale_key);

        let needs_render = self
            .page_texture
            .as_ref()
            .is_none_or(|c| c.key != desired_key);

        if needs_render {
            let renderer = self.renderer.as_ref()?;
            match renderer.render_page(page_index, target_scale) {
                Ok(rendered) => {
                    let image = ColorImage::from_rgba_unmultiplied(
                        [rendered.width, rendered.height],
                        &rendered.rgba,
                    );
                    let texture = ctx.load_texture(
                        format!("pdf_page_{}_{}", self.doc_revision, page_index),
                        image,
                        TextureOptions::LINEAR,
                    );
                    self.page_texture = Some(CachedPageTexture {
                        key: desired_key,
                        texture,
                    });
                }
                Err(err) => {
                    self.error_msg = Some(format!("Error renderizando página: {err}"));
                    return None;
                }
            }
        }

        self.page_texture.as_ref().map(|c| &c.texture)
    }

    fn copy_selected_text_to_clipboard(&mut self, ctx: &egui::Context) {
        if !self.copied_text_preview.is_empty() {
            ctx.copy_text(self.copied_text_preview.clone());
            let count = self.copied_text_preview.chars().count();
            self.status_msg = format!("Texto copiado al portapapeles ({count} caracteres).");
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let wants_kb = ctx.egui_wants_keyboard_input();

        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                Modifiers::CTRL | Modifiers::SHIFT,
                Key::T,
            ))
        }) {
            self.pref_tema = self.pref_tema.alternar(ctx.theme());
            tema::aplicar_preferencia(ctx, self.pref_tema);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::O))) {
            self.open_pdf_dialog();
        }
        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                Modifiers::CTRL | Modifiers::SHIFT,
                Key::S,
            ))
        }) {
            self.save_pdf(true);
        } else if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::S))) {
            self.save_pdf(false);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::P))) {
            self.print_current_document();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::F))) {
            self.left_tab = LeftTab::Search;
            self.focus_search = true;
        }

        if !wants_kb {
            if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::C))) {
                self.copy_selected_text_to_clipboard(ctx);
            }
            if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Z))) {
                self.undo();
            }
            if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Y))) {
                self.redo();
            }
            if ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
                && let Some(sel_id) = self.selected_overlay_id
            {
                self.push_undo();
                self.overlays.retain(|o| o.id != sel_id);
                self.selected_overlay_id = None;
                self.inline_edit_overlay_id = None;
            }
        }

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.inline_edit_overlay_id = None;
            self.inline_edit_field_idx = None;
            self.drag_action = None;
            self.copy_selection_rect = None;
        }

        // Ctrl + MouseWheel / trackpad pinch zoom (in egui 0.37 this goes to zoom_delta(), NOT smooth_scroll_delta).
        let zoom_delta = ctx.input(|i| i.zoom_delta());
        if (zoom_delta - 1.0).abs() > 0.001 {
            self.zoom = (self.zoom * zoom_delta).clamp(0.25, 4.0);
        }

        // Ctrl + Plus / Equals / Minus / 0 keyboard zoom shortcuts.
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Plus))
            || i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Equals)))
        {
            self.zoom = (self.zoom + 0.15).clamp(0.25, 4.0);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Minus))) {
            self.zoom = (self.zoom - 0.15).clamp(0.25, 4.0);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Num0))) {
            self.zoom = 1.0;
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.into_iter().find_map(|f| {
            let p = f.path();
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                .then(|| p.to_path_buf())
        }) {
            self.load_pdf_from_path(path);
        }
    }

    fn show_left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("consejo")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin { left: 14, right: 14, top: 8, bottom: 14 }))
            .show(ui, |ui| {
                c::consejo(
                    ui,
                    "Con Editar texto del PDF haz clic en cualquier texto para cambiarlo. Detecta su fuente, negrita o cursiva, tamaño y color, y solo tapa el texto original: el resto no se mueve.\nCtrl + rueda para zoom.",
                );
            });

        egui::CentralPanel::default()
            .frame(Frame::new().inner_margin(Margin { left: 14, right: 14, top: 14, bottom: 0 }))
            .show(ui, |ui| match self.left_tab {
                LeftTab::FormFields => self.show_form_fields_sidebar(ui),
                LeftTab::Overlays => self.show_overlays_sidebar(ui),
                LeftTab::Search => self.show_search_replace_sidebar(ui),
            });
    }

    fn show_form_fields_sidebar(&mut self, ui: &mut egui::Ui) {
        let nota = match self.form_fields.len() {
            0 => String::new(),
            1 => "1 campo".to_string(),
            n => format!("{n} campos"),
        };
        c::titulo_panel(ui, "Formularios", &nota);
        ui.add_space(6.0);

        if self.form_fields.is_empty() {
            let (titulo, ayuda) = if self.renderer.is_some() {
                (
                    "Este PDF no contiene campos de formulario",
                    "Usa \"Editar texto del PDF\" para hacer clic en cualquier celda o texto (ej. M3) y cambiarlo manteniendo su fuente sin mover el resto del documento.",
                )
            } else {
                ("Sin documento", "Los campos de formulario del PDF aparecerán aquí.")
            };
            c::caja_vacia(ui, Icono::Formularios, titulo, ayuda);
            return;
        }

        c::campo_con_icono(ui, Icono::Buscar, &mut self.field_filter, "Filtrar campos…");
        ui.add_space(4.0);

        let filter = self.field_filter.to_lowercase();
        let mut jump_to: Option<(usize, usize)> = None;
        let mut pending_snapshot: Option<EditorSnapshot> = None;

        ScrollArea::vertical().show(ui, |ui| {
            for idx in 0..self.form_fields.len() {
                let name = self.form_fields[idx].name.clone();
                if !filter.is_empty() && !name.to_lowercase().contains(&filter) {
                    continue;
                }

                let page_idx = self.form_fields[idx].page_index;
                let selected = self.selected_field_idx == Some(idx);

                let p = Paleta::actual(ui.ctx());
                let borde = if selected { p.acento } else { p.borde };
                let marco = Frame::new()
                    .stroke(Stroke::new(1.0, borde))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::same(8));
                marco.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let titulo = RichText::new(format!("{name} · pág. {}", page_idx + 1))
                        .size(12.0)
                        .family(tema::inter_medio());
                    let resp = ui.add(
                        egui::Button::selectable(selected, titulo)
                            .truncate()
                            .min_size(Vec2::new(ui.available_width(), 26.0)),
                    );
                    if resp.on_hover_text(&name).clicked() {
                        jump_to = Some((page_idx, idx));
                    }

                    let prev_snap = self.snapshot();
                    let field = &mut self.form_fields[idx];
                    let changed = match &field.kind {
                        FormFieldKind::Text => {
                            let resp = if field.multiline {
                                ui.add(
                                    egui::TextEdit::multiline(&mut field.value)
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY),
                                )
                            } else {
                                ui.add(
                                    egui::TextEdit::singleline(&mut field.value)
                                        .desired_width(f32::INFINITY),
                                )
                            };
                            resp.changed()
                        }
                        FormFieldKind::Checkbox { .. } => {
                            let mut checked = field.is_checked();
                            if ui.checkbox(&mut checked, "Marcado").changed() {
                                field.toggle_checkbox();
                                true
                            } else {
                                false
                            }
                        }
                        FormFieldKind::Choice { options } => {
                            let mut changed = false;
                            let opts = options.clone();
                            egui::ComboBox::from_id_salt(("sidebar_choice", idx))
                                .selected_text(&field.value)
                                .show_ui(ui, |ui| {
                                    for opt in opts {
                                        if ui
                                            .selectable_value(&mut field.value, opt.clone(), opt)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            changed
                        }
                    };

                    if changed {
                        pending_snapshot = Some(prev_snap);
                    }
                });
                ui.add_space(4.0);
            }
        });

        if let Some(snap) = pending_snapshot {
            self.undo_stack.push(snap);
            self.redo_stack.clear();
            self.dirty = true;
        }
        if let Some((page_idx, field_idx)) = jump_to {
            self.current_page = page_idx;
            self.selected_field_idx = Some(field_idx);
            self.selected_overlay_id = None;
        }
    }

    fn show_overlays_sidebar(&mut self, ui: &mut egui::Ui) {
        let aqui = self.overlays.iter().filter(|o| o.page_index == self.current_page).count();
        let nota = if self.overlays.is_empty() {
            String::new()
        } else {
            format!("{aqui} en esta página")
        };
        c::titulo_panel(ui, "Ediciones", &nota);
        ui.add_space(6.0);

        if self.overlays.is_empty() {
            c::caja_vacia(
                ui,
                Icono::Ediciones,
                "Todavía no hay ediciones",
                "Los textos editados o añadidos y las zonas tapadas aparecerán aquí.",
            );
            return;
        }

        let mut select_req: Option<(usize, u64)> = None;
        let mut delete_req: Option<u64> = None;

        ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for item in &self.overlays {
                let selected = self.selected_overlay_id == Some(item.id);
                let pag = item.page_index + 1;
                let (icono, titulo, detalle) = match item.kind {
                    OverlayKind::Whiteout => (
                        Icono::TaparZona,
                        "Zona tapada",
                        format!("{:.0} × {:.0} pt · pág. {pag}", item.width, item.height),
                    ),
                    OverlayKind::TextBox => {
                        // Las cajas creadas a partir de texto del PDF conservan su línea base.
                        let (icono, titulo) = if item.exact_baseline {
                            (Icono::Editar, "Texto editado")
                        } else {
                            (Icono::AnadirTexto, "Texto añadido")
                        };
                        let detalle = if item.text.is_empty() {
                            format!("(vacío) · pág. {pag}")
                        } else {
                            let corto: String = item.text.chars().take(16).collect();
                            let puntos = if item.text.chars().count() > 16 { "…" } else { "" };
                            format!("“{corto}{puntos}” · pág. {pag}")
                        };
                        (icono, titulo, detalle)
                    }
                };
                ui.push_id(item.id, |ui| {
                    let (fila, papelera) = c::fila_edicion(ui, icono, titulo, &detalle, selected);
                    if papelera.clicked() {
                        delete_req = Some(item.id);
                    } else if fila.clicked() {
                        select_req = Some((item.page_index, item.id));
                    }
                });
            }
        });

        if let Some((page_idx, id)) = select_req {
            self.current_page = page_idx;
            self.selected_overlay_id = Some(id);
            self.selected_field_idx = None;
        }
        if let Some(id) = delete_req {
            self.push_undo();
            self.overlays.retain(|o| o.id != id);
            if self.selected_overlay_id == Some(id) {
                self.selected_overlay_id = None;
                self.inline_edit_overlay_id = None;
            }
        }
    }

    fn show_search_replace_sidebar(&mut self, ui: &mut egui::Ui) {
        c::titulo_panel(ui, "Buscar", "");
        ui.add_space(6.0);
        let campo = c::campo_con_icono(ui, Icono::Buscar, &mut self.search_query, "Texto a buscar…");
        if self.focus_search {
            campo.request_focus();
            self.focus_search = false;
        }
        c::campo_con_icono(ui, Icono::Editar, &mut self.replace_query, "Reemplazar por…");
        ui.add_space(2.0);

        let has_doc = self.renderer.is_some();
        let can_run = has_doc && !self.search_query.trim().is_empty();

        ui.add_enabled_ui(can_run, |ui| {
            let ancho = ui.available_width();
            if c::boton_secundario(ui, None, "Reemplazar en esta página", ancho).clicked() {
                self.run_search_replace(false);
            }
            if c::boton_secundario(ui, None, "Reemplazar en todo el documento", ancho).clicked() {
                self.run_search_replace(true);
            }
        });

        ui.add_space(8.0);
        if !self.search_query.trim().is_empty() && has_doc {
            let query = self.search_query.to_lowercase();
            let page = self.current_page;
            let lines = self.ensure_detected_lines(page).to_vec();
            let matches: Vec<_> = lines
                .into_iter()
                .filter(|l| l.text.to_lowercase().contains(&query))
                .collect();
            c::etiqueta(ui, &format!("Coincidencias en esta página: {}", matches.len()));
            ScrollArea::vertical().show(ui, |ui| {
                for m in matches {
                    let boton = egui::Button::new(&m.text)
                        .truncate()
                        .min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add(boton).on_hover_text("Editar este texto").clicked() {
                        self.create_overlay_from_detected_line(&m);
                    }
                }
            });
        }
    }

    fn run_search_replace(&mut self, all_pages: bool) {
        let query = self.search_query.clone();
        if query.trim().is_empty() {
            return;
        }
        let replacement = self.replace_query.clone();
        let pages: Vec<usize> = if all_pages {
            (0..self.page_count).collect()
        } else {
            vec![self.current_page]
        };

        let mut created = 0usize;
        let mut to_add = Vec::new();

        for page_idx in pages {
            let lines = self.ensure_detected_lines(page_idx).to_vec();
            for line in lines {
                if line.text.contains(&query) {
                    let new_text = line.text.replace(&query, &replacement);
                    let [x, y, w, h] = line.visual_rect;
                    let id = self.next_overlay_id;
                    self.next_overlay_id += 1;
                    to_add.push(OverlayItem {
                        id,
                        page_index: page_idx,
                        kind: OverlayKind::TextBox,
                        x,
                        y,
                        width: (w + 60.0).max(60.0),
                        height: h.max(14.0),
                        text: new_text,
                        font: line.detected_font.clone(),
                        font_size: line.estimated_font_size,
                        horiz_scale: line.horiz_scale,
                        text_color: line.detected_color,
                        text_alpha: line.detected_alpha,
                        cover_mode: CoverMode::OriginalTextOnly(line.visual_rect),
                        bg_color: line.detected_bg_color,
                        align: TextAlign::Left,
                        exact_baseline: true,
                    });
                    created += 1;
                }
            }
        }

        if created > 0 {
            self.push_undo();
            self.overlays.extend(to_add);
            self.status_msg = format!("Se crearon {created} reemplazos editables.");
        } else {
            self.status_msg = "No se encontraron coincidencias exactas.".to_string();
        }
    }

    fn show_right_inspector(&mut self, ui: &mut egui::Ui) {
        let kind = self
            .selected_overlay_id
            .and_then(|id| self.overlays.iter().find(|o| o.id == id))
            .map(|o| o.kind);
        let has_field = self
            .selected_field_idx
            .is_some_and(|i| i < self.form_fields.len());
        let titulo = match kind {
            Some(OverlayKind::TextBox) => "Propiedades del texto",
            Some(OverlayKind::Whiteout) => "Propiedades del tapado",
            None if has_field => "Campo de formulario",
            None if self.tool == ToolMode::CopyText => "Texto seleccionado",
            None => "Estilo por defecto",
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(titulo).size(15.0).family(tema::inter_semibold()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if c::boton_icono(ui, Icono::Siguiente, "Ocultar propiedades", true, 28.0).clicked() {
                    self.inspector_open = false;
                }
            });
        });
        ui.add_space(6.0);
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| self.show_inspector_body(ui));
    }

    fn show_inspector_body(&mut self, ui: &mut egui::Ui) {
        if let Some(sel_id) = self.selected_overlay_id
            && let Some(pos) = self.overlays.iter().position(|o| o.id == sel_id)
        {
            let prev_snap = self.snapshot();
            let mut changed = false;
            let mut duplicate = false;
            let mut delete = false;

            {
                let available_fonts = &self.available_fonts;
                let item = &mut self.overlays[pos];
                if item.kind == OverlayKind::TextBox {
                    c::etiqueta(ui, "Contenido");
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut item.text)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.add_space(6.0);

                    c::etiqueta(ui, "Fuente");
                    egui::ComboBox::from_id_salt("insp_font")
                        .selected_text(item.font.display_label())
                        .truncate()
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            // Keep the detected original PDF font at the top if this item came from existing text.
                            if let FontChoice::Original(_) = &item.font {
                                let orig = item.font.clone();
                                let label = orig.display_label();
                                ui.selectable_value(&mut item.font, orig, label);
                                ui.separator();
                            }
                            for f in available_fonts {
                                if ui
                                    .selectable_value(&mut item.font, f.clone(), f.display_label())
                                    .changed()
                                {
                                    ensure_egui_font_registered(ui.ctx(), &item.font);
                                    changed = true;
                                }
                            }
                        });

                    changed |= c::propiedad(ui, "Tamaño", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut item.font_size)
                                .range(5.0..=72.0)
                                .suffix(" pt")
                                .speed(0.25),
                        )
                        .changed()
                    });
                    changed |= c::propiedad(ui, "Color del texto", |ui| {
                        ui.color_edit_button_srgb(&mut item.text_color).changed()
                    });
                    let mut opacity_pct = (item.text_alpha * 100.0).round();
                    if c::propiedad(ui, "Opacidad", |ui| {
                        ui.add(
                            egui::DragValue::new(&mut opacity_pct)
                                .range(5.0..=100.0)
                                .suffix(" %")
                                .speed(1.0),
                        )
                        .changed()
                    }) {
                        item.text_alpha = (opacity_pct / 100.0).clamp(0.05, 1.0);
                        changed = true;
                    }

                    c::etiqueta(ui, "Alineación");
                    let opciones = [TextAlign::Left, TextAlign::Center, TextAlign::Right]
                        .map(|a| (a, a.label()));
                    changed |= c::grupo_opciones(ui, &mut item.align, &opciones);

                    ui.separator();
                    c::etiqueta(ui, "Tapado del fondo");
                    let mut mode_idx = match item.cover_mode {
                        CoverMode::OriginalTextOnly(_) => 0,
                        CoverMode::FullBox => 1,
                        CoverMode::None => 2,
                    };
                    let orig_cover = match item.cover_mode {
                        CoverMode::OriginalTextOnly(r) => r,
                        _ => [item.x, item.y, item.width.min(90.0), item.height],
                    };
                    if ui
                        .radio_value(
                            &mut mode_idx,
                            0,
                            "Solo el texto original",
                        )
                        .on_hover_text("No tapa bordes ni columnas vecinas")
                        .changed()
                    {
                        item.cover_mode = CoverMode::OriginalTextOnly(orig_cover);
                        changed = true;
                    }
                    if ui
                        .radio_value(&mut mode_idx, 1, "Toda la caja")
                        .changed()
                    {
                        item.cover_mode = CoverMode::FullBox;
                        changed = true;
                    }
                    if ui
                        .radio_value(&mut mode_idx, 2, "Sin tapado (transparente)")
                        .changed()
                    {
                        item.cover_mode = CoverMode::None;
                        changed = true;
                    }
                }

                if !matches!(item.cover_mode, CoverMode::None) {
                    changed |= c::propiedad(ui, "Color del tapado", |ui| {
                        ui.color_edit_button_srgb(&mut item.bg_color).changed()
                    });
                }

                ui.separator();
                c::etiqueta(ui, "Posición y tamaño (pt)");
                egui::Grid::new("rect_grid").num_columns(4).min_col_width(0.0).show(ui, |ui| {
                    for (nombre, valor, rango, fin) in [
                        ("X", &mut item.x, f32::NEG_INFINITY..=f32::INFINITY, false),
                        ("Y", &mut item.y, f32::NEG_INFINITY..=f32::INFINITY, true),
                        ("Ancho", &mut item.width, 10.0..=2000.0, false),
                        ("Alto", &mut item.height, 8.0..=2000.0, true),
                    ] {
                        c::etiqueta(ui, nombre);
                        let control = egui::DragValue::new(valor)
                            .range(rango)
                            .max_decimals(1)
                            .speed(0.5);
                        changed |= ui.add_sized([72.0, 30.0], control).changed();
                        if fin {
                            ui.end_row();
                        }
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ancho = (ui.available_width() - 6.0) * 0.5;
                    if c::boton_secundario(ui, Some(Icono::Copiar), "Duplicar", ancho).clicked() {
                        duplicate = true;
                    }
                    if c::boton_secundario(ui, Some(Icono::Papelera), "Eliminar", ancho).clicked() {
                        delete = true;
                    }
                });
            }

            if changed {
                self.undo_stack.push(prev_snap);
                if self.undo_stack.len() > 60 {
                    self.undo_stack.remove(0);
                }
                self.redo_stack.clear();
                self.dirty = true;
            }
            if duplicate {
                self.push_undo();
                let mut copy = self.overlays[pos].clone();
                copy.id = self.next_overlay_id;
                self.next_overlay_id += 1;
                copy.x += 12.0;
                copy.y += 12.0;
                if let CoverMode::OriginalTextOnly(ref mut r) = copy.cover_mode {
                    r[0] += 12.0;
                    r[1] += 12.0;
                }
                self.selected_overlay_id = Some(copy.id);
                self.overlays.push(copy);
            }
            if delete {
                self.push_undo();
                self.overlays.remove(pos);
                self.selected_overlay_id = None;
                self.inline_edit_overlay_id = None;
            }
            return;
        }

        if let Some(field_idx) = self.selected_field_idx
            && let Some(field) = self.form_fields.get(field_idx)
        {
            ui.label(RichText::new(&field.name).family(tema::inter_semibold()));
            ui.label(format!("Página {}", field.page_index + 1));
            ui.add_space(6.0);

            let prev_snap = self.snapshot();
            let field_mut = &mut self.form_fields[field_idx];
            let changed = match &field_mut.kind {
                FormFieldKind::Text => {
                    c::etiqueta(ui, "Valor");
                    ui.add(
                        egui::TextEdit::multiline(&mut field_mut.value)
                            .desired_rows(if field_mut.multiline { 4 } else { 2 })
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                }
                FormFieldKind::Checkbox { .. } => {
                    let mut checked = field_mut.is_checked();
                    if ui.checkbox(&mut checked, "Casilla marcada").changed() {
                        field_mut.toggle_checkbox();
                        true
                    } else {
                        false
                    }
                }
                FormFieldKind::Choice { options } => {
                    let opts = options.clone();
                    let mut ch = false;
                    egui::ComboBox::from_id_salt("insp_choice")
                        .selected_text(&field_mut.value)
                        .show_ui(ui, |ui| {
                            for opt in opts {
                                if ui
                                    .selectable_value(&mut field_mut.value, opt.clone(), opt)
                                    .changed()
                                {
                                    ch = true;
                                }
                            }
                        });
                    ch
                }
            };
            if changed {
                self.undo_stack.push(prev_snap);
                self.redo_stack.clear();
                self.dirty = true;
            }
            return;
        }

        if self.tool == ToolMode::CopyText {
            if self.copied_text_preview.is_empty() {
                ui.label(
                    RichText::new(
                        "Haz clic sobre una línea o arrastra un rectángulo sobre el PDF para seleccionar texto y copiarlo con Ctrl+C.",
                    )
                    .weak()
                    .size(12.0),
                );
            } else {
                ui.add(
                    egui::TextEdit::multiline(&mut self.copied_text_preview)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                let ctx = ui.ctx().clone();
                let ancho = ui.available_width();
                if c::boton_secundario(ui, Some(Icono::Copiar), "Copiar al portapapeles", ancho).clicked() {
                    self.copy_selected_text_to_clipboard(&ctx);
                }
            }
            return;
        }

        c::etiqueta(ui, "Fuente al añadir texto");
        egui::ComboBox::from_id_salt("def_font")
            .selected_text(self.default_font.display_label())
            .truncate()
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for f in &self.available_fonts {
                    ui.selectable_value(&mut self.default_font, f.clone(), f.display_label());
                }
            });
        c::propiedad(ui, "Tamaño", |ui| {
            ui.add(
                egui::DragValue::new(&mut self.default_font_size)
                    .range(5.0..=72.0)
                    .suffix(" pt")
                    .speed(0.5),
            )
        });
        c::propiedad(ui, "Color", |ui| {
            ui.color_edit_button_srgb(&mut self.default_text_color)
        });
        ui.checkbox(&mut self.default_whiteout_bg, "Tapar fondo con blanco");
    }

    fn show_canvas(&mut self, ui: &mut egui::Ui) {
        if self.renderer.is_none() {
            self.show_welcome(ui);
            return;
        }

        let p = Paleta::actual(ui.ctx());
        let lienzo = ui.max_rect();
        let page_idx = self.current_page;
        let Some((page_w, page_h)) = self
            .renderer
            .as_ref()
            .and_then(|r| r.page_dimensions(page_idx))
        else {
            return;
        };

        let zoom = self.zoom;
        let display_size = Vec2::new(page_w * zoom, page_h * zoom);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let tex_id = self
            .get_or_render_page_texture(&ctx, page_idx, ppp)
            .map(|t| t.id());

        let detected_lines: Vec<DetectedTextLine> =
            if matches!(self.tool, ToolMode::EditExistingText | ToolMode::CopyText) {
                self.ensure_detected_lines(page_idx).to_vec()
            } else {
                Vec::new()
            };

        ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                let left_margin = ((avail_w - display_size.x) * 0.5).max(20.0);
                ui.horizontal(|ui| {
                    ui.add_space(left_margin);
                    ui.vertical(|ui| {
                        ui.add_space(28.0);
                        let (page_rect, response) =
                            ui.allocate_exact_size(display_size, Sense::click_and_drag());
                        let sombra = Shadow { offset: [0, 8], blur: 28, spread: 0, color: p.sombra };
                        ui.painter().add(sombra.as_shape(page_rect, CornerRadius::same(2)));
                        let painter = ui.painter_at(page_rect.expand(8.0));
                        painter.rect_filled(page_rect, CornerRadius::same(2), p.pagina);

                        if let Some(tid) = tex_id {
                            painter.image(
                                tid,
                                page_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }

                        self.draw_form_fields_on_canvas(&painter, page_rect, page_idx, zoom);
                        self.draw_overlays_on_canvas(&painter, page_rect, page_idx, zoom);

                        match self.tool {
                            ToolMode::EditExistingText => {
                                self.handle_existing_text_hover(
                                    ui,
                                    &painter,
                                    &response,
                                    page_rect,
                                    zoom,
                                    &detected_lines,
                                );
                            }
                            ToolMode::CopyText => {
                                self.handle_copy_text_interaction(
                                    ui,
                                    &painter,
                                    &response,
                                    page_rect,
                                    zoom,
                                    &detected_lines,
                                );
                            }
                            _ => {
                                self.handle_canvas_pointer(
                                    ui,
                                    &painter,
                                    &response,
                                    page_rect,
                                    page_idx,
                                    zoom,
                                );
                            }
                        }

                        self.draw_selection_chip(ui.painter(), page_rect, lienzo);
                        self.show_inline_editors(&ctx, page_rect, page_idx, zoom, lienzo);
                        // Deja sitio para la barra flotante al final de la página.
                        ui.add_space(84.0);
                    });
                });
            });

        self.show_floating_bar(&ctx, lienzo);
    }

    fn draw_form_fields_on_canvas(
        &self,
        painter: &egui::Painter,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
    ) {
        let p = Paleta::actual(painter.ctx());
        for (idx, field) in self.form_fields.iter().enumerate() {
            if field.page_index != page_idx {
                continue;
            }
            let r = pdf_to_screen_rect(page_rect, field.visual_rect, zoom);
            let is_sel = self.selected_field_idx == Some(idx);
            let is_modified = field.value != field.original_value;

            if is_modified || is_sel {
                painter.rect_filled(
                    r,
                    CornerRadius::same(2),
                    p.pagina.gamma_multiply(0.92),
                );
            } else {
                painter.rect_filled(
                    r,
                    CornerRadius::same(2),
                    p.acento.gamma_multiply(0.09),
                );
            }

            let stroke_color = if is_sel {
                p.acento
            } else {
                p.acento.gamma_multiply(0.45)
            };
            painter.rect_stroke(
                r,
                CornerRadius::same(2),
                Stroke::new(if is_sel { 1.8 } else { 1.0 }, stroke_color),
                StrokeKind::Inside,
            );

            if is_modified && self.inline_edit_field_idx != Some(idx) {
                match &field.kind {
                    FormFieldKind::Checkbox { .. } => {
                        if field.is_checked() {
                            painter.text(
                                r.center(),
                                egui::Align2::CENTER_CENTER,
                                "✔",
                                FontId::proportional((r.height() * 0.75).max(10.0)),
                                Color32::BLACK,
                            );
                        }
                    }
                    FormFieldKind::Text | FormFieldKind::Choice { .. } => {
                        painter.text(
                            Pos2::new(r.left() + 3.0, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            &field.value,
                            FontId::proportional((field.font_size * zoom).max(9.0)),
                            Color32::BLACK,
                        );
                    }
                }
            }
        }
    }

    fn draw_overlays_on_canvas(
        &self,
        painter: &egui::Painter,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
    ) {
        let p = Paleta::actual(painter.ctx());
        for item in &self.overlays {
            if item.page_index != page_idx {
                continue;
            }
            let r = pdf_to_screen_rect(page_rect, [item.x, item.y, item.width, item.height], zoom);
            let is_sel = self.selected_overlay_id == Some(item.id);

            let cover_screen = match item.cover_mode {
                CoverMode::OriginalTextOnly(cr) => Some(pdf_to_screen_rect(page_rect, cr, zoom)),
                CoverMode::FullBox => Some(r),
                CoverMode::None => None,
            };
            if let Some(cr) = cover_screen {
                let [bg_r, bg_g, bg_b] = item.bg_color;
                painter.rect_filled(cr, CornerRadius::ZERO, Color32::from_rgb(bg_r, bg_g, bg_b));
            }

            if item.kind == OverlayKind::TextBox && self.inline_edit_overlay_id != Some(item.id) {
                let lines = wrap_text_lines(
                    &item.text,
                    item.width,
                    &item.font,
                    item.font_size,
                    item.horiz_scale,
                    item.exact_baseline,
                );
                let line_h = item.font_size * 1.22 * zoom;
                let top_pad = if item.exact_baseline { 0.0 } else { 2.0 * zoom };
                let left_pad = if item.exact_baseline {
                    0.5 * zoom
                } else {
                    2.0 * zoom
                };
                let font_id = egui_font_id(&item.font, item.font_size * zoom);
                let alpha_u8 = (item.text_alpha * 255.0).round().clamp(10.0, 255.0) as u8;
                let color = Color32::from_rgba_unmultiplied(
                    item.text_color[0],
                    item.text_color[1],
                    item.text_color[2],
                    alpha_u8,
                );

                for (i, line) in lines.iter().enumerate() {
                    let y = r.top() + top_pad + (i as f32) * line_h;
                    if y > r.bottom() {
                        break;
                    }
                    let (pos, align) = match item.align {
                        TextAlign::Left => (Pos2::new(r.left() + left_pad, y), egui::Align2::LEFT_TOP),
                        TextAlign::Center => (Pos2::new(r.center().x, y), egui::Align2::CENTER_TOP),
                        TextAlign::Right => {
                            (Pos2::new(r.right() - left_pad, y), egui::Align2::RIGHT_TOP)
                        }
                    };
                    painter.text(pos, align, line, font_id.clone(), color);
                }
            }

            if is_sel {
                painter.rect_stroke(
                    r,
                    CornerRadius::ZERO,
                    Stroke::new(1.5, p.acento),
                    StrokeKind::Outside,
                );
                for handle in resize_handle_rects(r) {
                    painter.rect_filled(handle.1, CornerRadius::ZERO, p.pagina);
                    painter.rect_stroke(
                        handle.1,
                        CornerRadius::ZERO,
                        Stroke::new(1.5, p.acento),
                        StrokeKind::Inside,
                    );
                }
            } else if item.kind == OverlayKind::Whiteout && item.bg_color == [255, 255, 255] {
                c::rectangulo_punteado(painter, r, Stroke::new(1.5, p.acento));
            }
        }
    }

    fn handle_existing_text_hover(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        response: &egui::Response,
        page_rect: Rect,
        zoom: f32,
        detected_lines: &[DetectedTextLine],
    ) {
        let p = Paleta::actual(ui.ctx());
        let Some(hover_pos) = response.hover_pos() else {
            return;
        };

        let mut hovered_line: Option<&DetectedTextLine> = None;
        for line in detected_lines {
            let r = pdf_to_screen_rect(page_rect, line.visual_rect, zoom);
            if r.expand(2.5).contains(hover_pos) {
                hovered_line = Some(line);
                break;
            }
        }

        if let Some(line) = hovered_line {
            let r = pdf_to_screen_rect(page_rect, line.visual_rect, zoom);
            painter.rect_filled(
                r,
                CornerRadius::same(2),
                p.acento.gamma_multiply(0.11),
            );
            painter.rect_stroke(
                r,
                CornerRadius::same(2),
                Stroke::new(1.4, p.acento),
                StrokeKind::Outside,
            );
            ui.ctx().set_cursor_icon(CursorIcon::Text);

            if response.clicked() {
                ensure_egui_font_registered(ui.ctx(), &line.detected_font);
                self.create_overlay_from_detected_line(line);
            }
        }
    }

    fn handle_copy_text_interaction(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        response: &egui::Response,
        page_rect: Rect,
        zoom: f32,
        detected_lines: &[DetectedTextLine],
    ) {
        let p = Paleta::actual(ui.ctx());
        ui.ctx().set_cursor_icon(CursorIcon::Text);

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let hit = detected_lines.iter().find(|l| {
                pdf_to_screen_rect(page_rect, l.visual_rect, zoom)
                    .expand(2.5)
                    .contains(pos)
            });
            if let Some(line) = hit {
                self.copy_selection_rect = Some(line.visual_rect);
                self.copied_text_preview = line.text.clone();
                ui.ctx().copy_text(line.text.clone());
                self.status_msg = format!("Copiado: \"{}\"", line.text);
            } else {
                self.copy_selection_rect = None;
                self.copied_text_preview.clear();
            }
        }

        if response.drag_started()
            && let Some(start_pos) = response.interact_pointer_pos()
        {
            let start_pdf = screen_to_pdf_pos(page_rect, start_pos, zoom);
            self.drag_action = Some(DragAction::SelectCopyRect {
                start_pdf,
                current_pdf: start_pdf,
            });
        }

        if response.dragged()
            && let Some(curr_pos) = response.interact_pointer_pos()
            && let Some(DragAction::SelectCopyRect { start_pdf, .. }) = self.drag_action
        {
            let current_pdf = screen_to_pdf_pos(page_rect, curr_pos, zoom);
            self.drag_action = Some(DragAction::SelectCopyRect {
                start_pdf,
                current_pdf,
            });
            let x = start_pdf.x.min(current_pdf.x);
            let y = start_pdf.y.min(current_pdf.y);
            let w = (start_pdf.x - current_pdf.x).abs();
            let h = (start_pdf.y - current_pdf.y).abs();
            self.copy_selection_rect = Some([x, y, w, h]);
            self.update_copied_text_from_rect([x, y, w, h], detected_lines);
        }

        if response.drag_stopped()
            && let Some(DragAction::SelectCopyRect {
                start_pdf,
                current_pdf,
            }) = self.drag_action.take()
        {
            let x = start_pdf.x.min(current_pdf.x);
            let y = start_pdf.y.min(current_pdf.y);
            let w = (start_pdf.x - current_pdf.x).abs();
            let h = (start_pdf.y - current_pdf.y).abs();
            if w > 2.0 || h > 2.0 {
                self.copy_selection_rect = Some([x, y, w, h]);
                self.update_copied_text_from_rect([x, y, w, h], detected_lines);
                self.copy_selected_text_to_clipboard(ui.ctx());
            }
        }

        if let Some(sel) = self.copy_selection_rect {
            let sel_screen = pdf_to_screen_rect(page_rect, sel, zoom);
            painter.rect_stroke(
                sel_screen,
                CornerRadius::same(2),
                Stroke::new(1.0, p.acento),
                StrokeKind::Inside,
            );
            let sel_rect = Rect::from_min_size(Pos2::new(sel[0], sel[1]), Vec2::new(sel[2], sel[3]));
            for line in detected_lines {
                let lr = Rect::from_min_size(
                    Pos2::new(line.visual_rect[0], line.visual_rect[1]),
                    Vec2::new(line.visual_rect[2], line.visual_rect[3]),
                );
                if sel_rect.intersects(lr) {
                    let sr = pdf_to_screen_rect(page_rect, line.visual_rect, zoom);
                    painter.rect_filled(
                        sr,
                        CornerRadius::same(2),
                        p.acento.gamma_multiply(0.25),
                    );
                }
            }
        }
    }

    fn update_copied_text_from_rect(&mut self, sel: [f32; 4], detected_lines: &[DetectedTextLine]) {
        let sel_rect = Rect::from_min_size(Pos2::new(sel[0], sel[1]), Vec2::new(sel[2], sel[3]));
        let mut hits: Vec<&DetectedTextLine> = detected_lines
            .iter()
            .filter(|l| {
                let lr = Rect::from_min_size(
                    Pos2::new(l.visual_rect[0], l.visual_rect[1]),
                    Vec2::new(l.visual_rect[2], l.visual_rect[3]),
                );
                sel_rect.intersects(lr)
            })
            .collect();

        hits.sort_by(|a, b| {
            let y_diff = a.baseline_y - b.baseline_y;
            if y_diff.abs() <= 4.0 {
                a.visual_rect[0].total_cmp(&b.visual_rect[0])
            } else {
                a.baseline_y.total_cmp(&b.baseline_y)
            }
        });

        let mut out = String::new();
        let mut last_y: Option<f32> = None;
        for h in hits {
            if let Some(ly) = last_y {
                if (h.baseline_y - ly).abs() <= 4.0 {
                    out.push(' ');
                } else {
                    out.push('\n');
                }
            }
            out.push_str(&h.text);
            last_y = Some(h.baseline_y);
        }
        self.copied_text_preview = out;
    }

    fn create_overlay_from_detected_line(&mut self, line: &DetectedTextLine) {
        self.push_undo();
        let [x, y, w, h] = line.visual_rect;
        let id = self.next_overlay_id;
        self.next_overlay_id += 1;
        self.overlays.push(OverlayItem {
            id,
            page_index: self.current_page,
            kind: OverlayKind::TextBox,
            x,
            y,
            width: (w + 90.0).max(80.0),
            height: h.max(12.0),
            text: line.text.clone(),
            font: line.detected_font.clone(),
            font_size: line.estimated_font_size,
            horiz_scale: line.horiz_scale,
            text_color: line.detected_color,
            text_alpha: line.detected_alpha,
            cover_mode: CoverMode::OriginalTextOnly(line.visual_rect),
            bg_color: line.detected_bg_color,
            align: TextAlign::Left,
            exact_baseline: true,
        });
        // Also adopt detected font/color/opacity as default for subsequent "Añadir texto" boxes.
        self.default_font = line.detected_font.clone();
        self.default_font_size = line.estimated_font_size;
        self.default_text_color = line.detected_color;
        self.default_text_alpha = line.detected_alpha;
        self.selected_overlay_id = Some(id);
        self.selected_field_idx = None;
        self.inline_edit_overlay_id = Some(id);
        self.inline_edit_field_idx = None;
        self.request_inline_focus = true;
        self.tool = ToolMode::Select;
        self.status_msg = format!(
            "Editando \"{}\" ({}, {:.1} pt). Solo se tapará el texto original.",
            line.text,
            line.detected_font.display_label(),
            line.estimated_font_size
        );
    }

    fn handle_canvas_pointer(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        response: &egui::Response,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
    ) {
        let p = Paleta::actual(ui.ctx());
        if let Some(hover_pos) = response.hover_pos()
            && self.tool == ToolMode::Select
            && let Some(sel_id) = self.selected_overlay_id
            && let Some(item) = self
                .overlays
                .iter()
                .find(|o| o.id == sel_id && o.page_index == page_idx)
        {
            let r = pdf_to_screen_rect(page_rect, [item.x, item.y, item.width, item.height], zoom);
            for (handle, hr) in resize_handle_rects(r) {
                if hr.expand(3.0).contains(hover_pos) {
                    let icon = match handle {
                        ResizeHandle::TopLeft | ResizeHandle::BottomRight => CursorIcon::ResizeNwSe,
                        ResizeHandle::TopRight | ResizeHandle::BottomLeft => CursorIcon::ResizeNeSw,
                    };
                    ui.ctx().set_cursor_icon(icon);
                    break;
                }
            }
        }

        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(hit_id) = self.hit_test_overlay(page_rect, page_idx, zoom, pos)
        {
            let is_textbox = self
                .overlays
                .iter()
                .any(|o| o.id == hit_id && o.kind == OverlayKind::TextBox);
            if is_textbox {
                self.selected_overlay_id = Some(hit_id);
                self.inline_edit_overlay_id = Some(hit_id);
                self.inline_edit_field_idx = None;
                self.request_inline_focus = true;
            }
        }

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            match self.tool {
                ToolMode::Select => {
                    if let Some(hit_id) = self.hit_test_overlay(page_rect, page_idx, zoom, pos) {
                        self.selected_overlay_id = Some(hit_id);
                        self.selected_field_idx = None;
                        self.inline_edit_field_idx = None;
                        if self.inline_edit_overlay_id != Some(hit_id) {
                            self.inline_edit_overlay_id = None;
                        }
                    } else if let Some(field_idx) =
                        self.hit_test_form_field(page_rect, page_idx, zoom, pos)
                    {
                        self.selected_overlay_id = None;
                        self.inline_edit_overlay_id = None;
                        self.selected_field_idx = Some(field_idx);

                        let is_checkbox = matches!(
                            self.form_fields[field_idx].kind,
                            FormFieldKind::Checkbox { .. }
                        );
                        if is_checkbox {
                            self.push_undo();
                            self.form_fields[field_idx].toggle_checkbox();
                            self.inline_edit_field_idx = None;
                        } else {
                            self.inline_edit_field_idx = Some(field_idx);
                            self.request_inline_focus = true;
                        }
                    } else {
                        self.selected_overlay_id = None;
                        self.selected_field_idx = None;
                        self.inline_edit_overlay_id = None;
                        self.inline_edit_field_idx = None;
                    }
                }
                ToolMode::AddText => {
                    let pdf_pos = screen_to_pdf_pos(page_rect, pos, zoom);
                    self.push_undo();
                    let id = self.next_overlay_id;
                    self.next_overlay_id += 1;
                    self.overlays.push(OverlayItem {
                        id,
                        page_index: page_idx,
                        kind: OverlayKind::TextBox,
                        x: pdf_pos.x,
                        y: pdf_pos.y,
                        width: 170.0,
                        height: (self.default_font_size * 1.8).max(22.0),
                        text: String::new(),
                        font: self.default_font.clone(),
                        font_size: self.default_font_size,
                        horiz_scale: 1.0,
                        text_color: self.default_text_color,
                        text_alpha: self.default_text_alpha,
                        cover_mode: if self.default_whiteout_bg {
                            CoverMode::FullBox
                        } else {
                            CoverMode::None
                        },
                        bg_color: [255, 255, 255],
                        align: TextAlign::Left,
                        exact_baseline: false,
                    });
                    self.selected_overlay_id = Some(id);
                    self.selected_field_idx = None;
                    self.inline_edit_overlay_id = Some(id);
                    self.request_inline_focus = true;
                    self.tool = ToolMode::Select;
                }
                ToolMode::Whiteout | ToolMode::EditExistingText | ToolMode::CopyText => {}
            }
        }

        if response.drag_started()
            && let Some(start_pos) = response.interact_pointer_pos()
        {
            match self.tool {
                ToolMode::Select => {
                    if let Some(sel_id) = self.selected_overlay_id
                        && let Some(orig_rect) = self
                            .overlays
                            .iter()
                            .find(|o| o.id == sel_id && o.page_index == page_idx)
                            .map(|item| [item.x, item.y, item.width, item.height])
                    {
                        let r = pdf_to_screen_rect(page_rect, orig_rect, zoom);
                        for (handle, hr) in resize_handle_rects(r) {
                            if hr.expand(4.0).contains(start_pos) {
                                self.push_undo();
                                self.drag_action = Some(DragAction::ResizeOverlay {
                                    id: sel_id,
                                    handle,
                                    orig_rect,
                                    pointer_start: start_pos,
                                });
                                return;
                            }
                        }
                    }

                    if let Some(hit_id) = self.hit_test_overlay(page_rect, page_idx, zoom, start_pos)
                        && let Some((start_x, start_y)) = self
                            .overlays
                            .iter()
                            .find(|o| o.id == hit_id)
                            .map(|item| (item.x, item.y))
                    {
                        self.push_undo();
                        self.selected_overlay_id = Some(hit_id);
                        self.inline_edit_overlay_id = None;
                        self.drag_action = Some(DragAction::MoveOverlay {
                            id: hit_id,
                            start_x,
                            start_y,
                            pointer_start: start_pos,
                        });
                    }
                }
                ToolMode::AddText => {
                    let pdf_pos = screen_to_pdf_pos(page_rect, start_pos, zoom);
                    self.drag_action = Some(DragAction::CreateBox {
                        kind: OverlayKind::TextBox,
                        start_pdf: pdf_pos,
                        current_pdf: pdf_pos,
                    });
                }
                ToolMode::Whiteout => {
                    let pdf_pos = screen_to_pdf_pos(page_rect, start_pos, zoom);
                    self.drag_action = Some(DragAction::CreateBox {
                        kind: OverlayKind::Whiteout,
                        start_pdf: pdf_pos,
                        current_pdf: pdf_pos,
                    });
                }
                ToolMode::EditExistingText | ToolMode::CopyText => {}
            }
        }

        if response.dragged()
            && let Some(curr_pos) = response.interact_pointer_pos()
            && let Some(action) = self.drag_action
        {
            match action {
                DragAction::MoveOverlay {
                    id,
                    start_x,
                    start_y,
                    pointer_start,
                } => {
                    let dx = (curr_pos.x - pointer_start.x) / zoom;
                    let dy = (curr_pos.y - pointer_start.y) / zoom;
                    if let Some(item) = self.overlays.iter_mut().find(|o| o.id == id) {
                        item.x = (start_x + dx).max(0.0);
                        item.y = (start_y + dy).max(0.0);
                    }
                }
                DragAction::ResizeOverlay {
                    id,
                    handle,
                    orig_rect,
                    pointer_start,
                } => {
                    let dx = (curr_pos.x - pointer_start.x) / zoom;
                    let dy = (curr_pos.y - pointer_start.y) / zoom;
                    let [ox, oy, ow, oh] = orig_rect;
                    if let Some(item) = self.overlays.iter_mut().find(|o| o.id == id) {
                        match handle {
                            ResizeHandle::TopLeft => {
                                let new_w = (ow - dx).max(16.0);
                                let new_h = (oh - dy).max(12.0);
                                item.x = ox + (ow - new_w);
                                item.y = oy + (oh - new_h);
                                item.width = new_w;
                                item.height = new_h;
                            }
                            ResizeHandle::TopRight => {
                                let new_h = (oh - dy).max(12.0);
                                item.y = oy + (oh - new_h);
                                item.width = (ow + dx).max(16.0);
                                item.height = new_h;
                            }
                            ResizeHandle::BottomLeft => {
                                let new_w = (ow - dx).max(16.0);
                                item.x = ox + (ow - new_w);
                                item.width = new_w;
                                item.height = (oh + dy).max(12.0);
                            }
                            ResizeHandle::BottomRight => {
                                item.width = (ow + dx).max(16.0);
                                item.height = (oh + dy).max(12.0);
                            }
                        }
                    }
                }
                DragAction::CreateBox {
                    kind, start_pdf, ..
                } => {
                    let current_pdf = screen_to_pdf_pos(page_rect, curr_pos, zoom);
                    self.drag_action = Some(DragAction::CreateBox {
                        kind,
                        start_pdf,
                        current_pdf,
                    });
                    let preview = Rect::from_two_pos(
                        Pos2::new(
                            page_rect.left() + start_pdf.x * zoom,
                            page_rect.top() + start_pdf.y * zoom,
                        ),
                        Pos2::new(
                            page_rect.left() + current_pdf.x * zoom,
                            page_rect.top() + current_pdf.y * zoom,
                        ),
                    );
                    painter.rect_filled(
                        preview,
                        CornerRadius::ZERO,
                        p.pagina.gamma_multiply(0.78),
                    );
                    painter.rect_stroke(
                        preview,
                        CornerRadius::ZERO,
                        Stroke::new(1.5, p.acento),
                        StrokeKind::Inside,
                    );
                }
                DragAction::SelectCopyRect { .. } => {}
            }
        }

        if response.drag_stopped()
            && let Some(action) = self.drag_action.take()
            && let DragAction::CreateBox {
                kind,
                start_pdf,
                current_pdf,
            } = action
        {
            let x = start_pdf.x.min(current_pdf.x).max(0.0);
            let y = start_pdf.y.min(current_pdf.y).max(0.0);
            let width = (start_pdf.x - current_pdf.x).abs().max(24.0);
            let height = (start_pdf.y - current_pdf.y).abs().max(16.0);
            self.push_undo();
            let id = self.next_overlay_id;
            self.next_overlay_id += 1;
            self.overlays.push(OverlayItem {
                id,
                page_index: page_idx,
                kind,
                x,
                y,
                width,
                height,
                text: String::new(),
                font: self.default_font.clone(),
                font_size: self.default_font_size,
                horiz_scale: 1.0,
                text_color: self.default_text_color,
                text_alpha: self.default_text_alpha,
                cover_mode: if kind == OverlayKind::Whiteout || self.default_whiteout_bg {
                    CoverMode::FullBox
                } else {
                    CoverMode::None
                },
                bg_color: [255, 255, 255],
                align: TextAlign::Left,
                exact_baseline: false,
            });
            self.selected_overlay_id = Some(id);
            if kind == OverlayKind::TextBox {
                self.inline_edit_overlay_id = Some(id);
                self.request_inline_focus = true;
            }
            self.tool = ToolMode::Select;
        }
    }

    fn show_inline_editors(
        &mut self,
        ctx: &egui::Context,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
        lienzo: Rect,
    ) {
        if let Some(edit_id) = self.inline_edit_overlay_id
            && let Some(pos) = self
                .overlays
                .iter()
                .position(|o| o.id == edit_id && o.page_index == page_idx)
        {
            let item_rect = {
                let o = &self.overlays[pos];
                pdf_to_screen_rect(page_rect, [o.x, o.y, o.width, o.height], zoom)
            };
            let prev_snap = self.snapshot();
            let mut changed = false;

            egui::Area::new(egui::Id::unique(("inline_overlay", edit_id)))
                .fixed_pos(item_rect.min)
                .constrain(false)
                .order(egui::Order::Middle)
                .show(ctx, |ui| {
                    // Se escribe sobre la página, que es blanca también en tema oscuro.
                    *ui.visuals_mut() = tema::visuals(&tema::CLARO, false);
                    ui.shrink_clip_rect(lienzo);
                    let o = &mut self.overlays[pos];
                    let font = egui_font_id(&o.font, o.font_size * zoom);
                    let alpha_u8 = (o.text_alpha * 255.0).round().clamp(10.0, 255.0) as u8;
                    let resp = ui.add_sized(
                        item_rect.size().max(Vec2::new(110.0, 22.0)),
                        egui::TextEdit::multiline(&mut o.text)
                            .desired_rows(1)
                            .margin(Margin::symmetric(1, 0))
                            .font(font)
                            .text_color(Color32::from_rgba_unmultiplied(
                                o.text_color[0],
                                o.text_color[1],
                                o.text_color[2],
                                alpha_u8,
                            )),
                    );
                    if self.request_inline_focus {
                        resp.request_focus();
                        self.request_inline_focus = false;
                    }
                    if resp.changed() {
                        changed = true;
                    }
                });

            if changed {
                self.undo_stack.push(prev_snap);
                self.redo_stack.clear();
                self.dirty = true;
            }
        }

        if let Some(field_idx) = self.inline_edit_field_idx
            && let Some(field) = self.form_fields.get(field_idx)
            && field.page_index == page_idx
        {
            let r = pdf_to_screen_rect(page_rect, field.visual_rect, zoom);
            let prev_snap = self.snapshot();
            let mut changed = false;

            egui::Area::new(egui::Id::unique(("inline_field", field_idx)))
                .fixed_pos(r.min)
                .constrain(false)
                .order(egui::Order::Middle)
                .show(ctx, |ui| {
                    // Se escribe sobre la página, que es blanca también en tema oscuro.
                    *ui.visuals_mut() = tema::visuals(&tema::CLARO, false);
                    ui.shrink_clip_rect(lienzo);
                    let f = &mut self.form_fields[field_idx];
                    match &f.kind {
                        FormFieldKind::Text => {
                            let font = FontId::proportional((f.font_size * zoom).max(10.0));
                            let edit = if f.multiline {
                                egui::TextEdit::multiline(&mut f.value).font(font)
                            } else {
                                egui::TextEdit::singleline(&mut f.value).font(font)
                            };
                            let edit = edit.desired_rows(1).margin(Margin::symmetric(3, 1));
                            let resp = ui.add_sized(r.size().max(Vec2::new(60.0, 20.0)), edit);
                            if self.request_inline_focus {
                                resp.request_focus();
                                self.request_inline_focus = false;
                            }
                            if resp.changed() {
                                changed = true;
                            }
                        }
                        FormFieldKind::Choice { options } => {
                            let opts = options.clone();
                            egui::ComboBox::from_id_salt(("inline_choice", field_idx))
                                .selected_text(&f.value)
                                .width(r.width().max(100.0))
                                .show_ui(ui, |ui| {
                                    for opt in opts {
                                        if ui
                                            .selectable_value(&mut f.value, opt.clone(), opt)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        }
                        FormFieldKind::Checkbox { .. } => {}
                    }
                });

            if changed {
                self.undo_stack.push(prev_snap);
                self.redo_stack.clear();
                self.dirty = true;
            }
        }
    }

    fn hit_test_overlay(
        &self,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
        pos: Pos2,
    ) -> Option<u64> {
        for item in self.overlays.iter().rev() {
            if item.page_index != page_idx {
                continue;
            }
            let r = pdf_to_screen_rect(page_rect, [item.x, item.y, item.width, item.height], zoom);
            if r.expand(3.0).contains(pos) {
                return Some(item.id);
            }
        }
        None
    }

    fn hit_test_form_field(
        &self,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
        pos: Pos2,
    ) -> Option<usize> {
        for (idx, field) in self.form_fields.iter().enumerate().rev() {
            if field.page_index != page_idx {
                continue;
            }
            let r = pdf_to_screen_rect(page_rect, field.visual_rect, zoom);
            if r.expand(2.0).contains(pos) {
                return Some(idx);
            }
        }
        None
    }
}

impl eframe::App for PdfEditorApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(CLAVE_TEMA, self.pref_tema.como_texto().to_owned());
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcuts(&ctx);

        let file_label = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Sin archivo")
            .to_owned();
        let dirty_mark = if self.dirty { " *" } else { "" };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "Editor PDF — {file_label}{dirty_mark}"
        )));

        let p = Paleta::actual(&ctx);
        // Con escalas como 125 % puede quedar un píxel libre entre paneles: que no se vea el fondo.
        ui.painter().rect_filled(ui.max_rect(), CornerRadius::ZERO, p.borde);
        let barra = |fondo: Color32, x: i8| {
            Frame::new().fill(fondo).inner_margin(Margin::symmetric(x, 0))
        };

        egui::Panel::top("barra_titulo")
            .exact_size(34.0)
            .resizable(false)
            .frame(barra(p.barras, 0))
            .show(ui, |ui| self.show_title_bar(ui, &format!("{file_label}{dirty_mark}")));

        egui::Panel::top("toolbar")
            .exact_size(54.0)
            .resizable(false)
            .frame(barra(p.paneles, 14))
            .show(ui, |ui| self.show_toolbar(ui));

        egui::Panel::bottom("status_bar")
            .exact_size(30.0)
            .resizable(false)
            .frame(barra(p.barras, 14))
            .show(ui, |ui| self.show_status_bar(ui));

        egui::Panel::left("riel")
            .exact_size(60.0)
            .resizable(false)
            .frame(Frame::new().fill(p.barras).inner_margin(Margin { top: 12, ..Margin::ZERO }))
            .show(ui, |ui| self.show_rail(ui));

        egui::Panel::left("left_panel")
            .default_size(300.0)
            .min_size(230.0)
            .frame(Frame::new().fill(p.paneles))
            .show(ui, |ui| self.show_left_panel(ui));

        // Al estrechar la ventana se oculta el panel derecho para dejar sitio a la página;
        // sigue a un clic de distancia.
        let narrow = ctx.content_rect().width() < 1060.0;
        if narrow != self.narrow_window {
            self.narrow_window = narrow;
            self.inspector_open = !narrow;
        }

        if self.inspector_open {
            egui::Panel::right("right_panel")
                .default_size(272.0)
                .min_size(250.0)
                .frame(Frame::new().fill(p.paneles).inner_margin(Margin::symmetric(16, 14)))
                .show(ui, |ui| self.show_right_inspector(ui));
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.lienzo))
            .show(ui, |ui| {
                let lienzo = ui.max_rect();
                self.show_canvas(ui);
                if !self.inspector_open {
                    self.show_inspector_toggle(&ctx, lienzo);
                }
            });

        Self::handle_window_resize(&ctx);
    }
}

fn pdf_to_screen_rect(page_rect: Rect, r: [f32; 4], zoom: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(page_rect.left() + r[0] * zoom, page_rect.top() + r[1] * zoom),
        Vec2::new(r[2] * zoom, r[3] * zoom),
    )
}

fn screen_to_pdf_pos(page_rect: Rect, pos: Pos2, zoom: f32) -> Pos2 {
    Pos2::new(
        ((pos.x - page_rect.left()) / zoom).max(0.0),
        ((pos.y - page_rect.top()) / zoom).max(0.0),
    )
}

fn resize_handle_rects(r: Rect) -> [(ResizeHandle, Rect); 4] {
    let s = Vec2::splat(7.0);
    [
        (ResizeHandle::TopLeft, Rect::from_center_size(r.left_top(), s)),
        (
            ResizeHandle::TopRight,
            Rect::from_center_size(r.right_top(), s),
        ),
        (
            ResizeHandle::BottomLeft,
            Rect::from_center_size(r.left_bottom(), s),
        ),
        (
            ResizeHandle::BottomRight,
            Rect::from_center_size(r.right_bottom(), s),
        ),
    ]
}

use crate::fonts::{
    curated_ui_fonts, egui_font_id, ensure_egui_font_registered, register_egui_fonts,
};
use crate::model::{
    CoverMode, DetectedTextLine, EditorSnapshot, FontChoice, FormField, FormFieldKind,
    OverlayItem, OverlayKind, StandardPdfFont, TextAlign, ToolMode, wrap_text_lines,
};
use crate::pdf_edit::{
    apply_edits_to_bytes, create_sample_pdf, extract_form_fields, save_pdf_file,
};
use crate::pdf_render::PdfRenderer;
use crate::win_print::print_pdf_bytes;
use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Key, Modifiers, Pos2,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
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
}

impl PdfEditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        register_egui_fonts(&cc.egui_ctx);
        Self::configure_visuals(&cc.egui_ctx);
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
        }
    }

    fn configure_visuals(ctx: &egui::Context) {
        let mut visuals = egui::Visuals::light();
        visuals.window_corner_radius = CornerRadius::same(6);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(5);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(5);
        visuals.widgets.active.corner_radius = CornerRadius::same(5);
        visuals.selection.bg_fill = Color32::from_rgb(37, 99, 235);
        ctx.set_visuals(visuals);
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

    fn show_toolbar(&mut self, ui: &mut egui::Ui) {
        let has_doc = self.renderer.is_some();

        // Row 1: File, Print, History, Pagination, and Zoom (never clipped).
        ui.horizontal_wrapped(|ui| {
            if ui.button("📂 Abrir").on_hover_text("Ctrl+O").clicked() {
                self.open_pdf_dialog();
            }
            if ui
                .add_enabled(has_doc, egui::Button::new("💾 Guardar"))
                .on_hover_text("Ctrl+S")
                .clicked()
            {
                self.save_pdf(false);
            }
            if ui
                .add_enabled(has_doc, egui::Button::new("Guardar como..."))
                .on_hover_text("Ctrl+Shift+S")
                .clicked()
            {
                self.save_pdf(true);
            }
            if ui
                .add_enabled(has_doc, egui::Button::new("🖨 Imprimir"))
                .on_hover_text("Impresión nativa (Ctrl+P)")
                .clicked()
            {
                self.print_current_document();
            }

            ui.separator();

            if ui
                .add_enabled(!self.undo_stack.is_empty(), egui::Button::new("↩"))
                .on_hover_text("Deshacer (Ctrl+Z)")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(!self.redo_stack.is_empty(), egui::Button::new("↪"))
                .on_hover_text("Rehacer (Ctrl+Y)")
                .clicked()
            {
                self.redo();
            }

            if has_doc {
                ui.separator();
                if ui
                    .add_enabled(self.current_page > 0, egui::Button::new("◀"))
                    .clicked()
                {
                    self.current_page -= 1;
                    self.inline_edit_overlay_id = None;
                    self.inline_edit_field_idx = None;
                    self.copy_selection_rect = None;
                }
                ui.label(format!(
                    "Pág. {} / {}",
                    self.current_page + 1,
                    self.page_count.max(1)
                ));
                if ui
                    .add_enabled(
                        self.current_page + 1 < self.page_count,
                        egui::Button::new("▶"),
                    )
                    .clicked()
                {
                    self.current_page += 1;
                    self.inline_edit_overlay_id = None;
                    self.inline_edit_field_idx = None;
                    self.copy_selection_rect = None;
                }

                ui.separator();

                if ui.button("➖").on_hover_text("Alejar (Ctrl + -)").clicked() {
                    self.zoom = (self.zoom - 0.15).clamp(0.25, 4.0);
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                if ui.button("➕").on_hover_text("Acercar (Ctrl + +)").clicked() {
                    self.zoom = (self.zoom + 0.15).clamp(0.25, 4.0);
                }
                if ui.button("100%").on_hover_text("Restablecer (Ctrl + 0)").clicked() {
                    self.zoom = 1.0;
                }
            }
        });

        ui.separator();

        // Row 2: Editing & selection tools.
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.tool, ToolMode::Select, "🖱 Rellenar / Mover")
                .on_hover_text("Rellenar formularios o mover/editar cajas");
            ui.selectable_value(&mut self.tool, ToolMode::CopyText, "📋 Copiar texto")
                .on_hover_text("Selecciona texto del PDF y cópialo con Ctrl+C");
            ui.selectable_value(
                &mut self.tool,
                ToolMode::EditExistingText,
                "✏ Editar texto del PDF",
            )
            .on_hover_text(
                "Clic sobre una celda o línea de texto para editarla con la misma fuente sin mover lo de al lado",
            );
            ui.selectable_value(&mut self.tool, ToolMode::AddText, "🔤 Añadir texto")
                .on_hover_text("Clic o arrastra para añadir texto nuevo");
            ui.selectable_value(&mut self.tool, ToolMode::Whiteout, "⬜ Tapar zona")
                .on_hover_text("Arrastra para cubrir contenido con color sólido");

            if self.tool == ToolMode::CopyText && !self.copied_text_preview.is_empty() {
                ui.separator();
                let ctx = ui.ctx().clone();
                if ui.button("Copiar selección (Ctrl+C)").clicked() {
                    self.copy_selected_text_to_clipboard(&ctx);
                }
            }
        });
    }

    fn show_left_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.left_tab, LeftTab::FormFields, "Formularios");
            ui.selectable_value(&mut self.left_tab, LeftTab::Overlays, "Ediciones");
            ui.selectable_value(&mut self.left_tab, LeftTab::Search, "Buscar");
        });
        ui.separator();

        match self.left_tab {
            LeftTab::FormFields => self.show_form_fields_sidebar(ui),
            LeftTab::Overlays => self.show_overlays_sidebar(ui),
            LeftTab::Search => self.show_search_replace_sidebar(ui),
        }
    }

    fn show_form_fields_sidebar(&mut self, ui: &mut egui::Ui) {
        if self.form_fields.is_empty() {
            ui.label(
                RichText::new("Este PDF no contiene campos de formulario (AcroForm).")
                    .weak()
                    .size(12.0),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Usa \"Editar texto del PDF\" para clicar cualquier celda o texto (ej. M3) y cambiarlo manteniendo su fuente sin mover el resto del documento.",
                )
                .size(12.0),
            );
            return;
        }

        ui.horizontal(|ui| {
            ui.label("Filtrar:");
            ui.text_edit_singleline(&mut self.field_filter);
        });
        ui.separator();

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

                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        let label = format!("P.{} • {}", page_idx + 1, name);
                        if ui.selectable_label(selected, label).clicked() {
                            jump_to = Some((page_idx, idx));
                        }
                    });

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
        if self.overlays.is_empty() {
            ui.label(RichText::new("No hay cajas de texto ni tapados añadidos.").weak());
            return;
        }

        let mut select_req: Option<(usize, u64)> = None;
        let mut delete_req: Option<u64> = None;

        ScrollArea::vertical().show(ui, |ui| {
            for item in &self.overlays {
                let selected = self.selected_overlay_id == Some(item.id);
                let title = match item.kind {
                    OverlayKind::Whiteout => format!("P.{} • ⬜ Tapado", item.page_index + 1),
                    OverlayKind::TextBox => {
                        let preview: String = item.text.chars().take(24).collect();
                        let preview = preview.replace('\n', " ");
                        format!(
                            "P.{} • 🔤 {}",
                            item.page_index + 1,
                            if preview.is_empty() { "(vacío)" } else { &preview }
                        )
                    }
                };
                ui.horizontal(|ui| {
                    if ui.selectable_label(selected, title).clicked() {
                        select_req = Some((item.page_index, item.id));
                    }
                    if ui.small_button("🗑").clicked() {
                        delete_req = Some(item.id);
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
        ui.label("Buscar texto en el PDF:");
        ui.add(egui::TextEdit::singleline(&mut self.search_query).hint_text("Texto a buscar..."));
        ui.add_space(4.0);
        ui.label("Reemplazar por:");
        ui.add(egui::TextEdit::singleline(&mut self.replace_query).hint_text("Nuevo texto..."));
        ui.add_space(8.0);

        let has_doc = self.renderer.is_some();
        let can_run = has_doc && !self.search_query.trim().is_empty();

        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_run, egui::Button::new("Reemplazar en página"))
                .clicked()
            {
                self.run_search_replace(false);
            }
            if ui
                .add_enabled(can_run, egui::Button::new("Reemplazar todo"))
                .clicked()
            {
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
            ui.label(format!("Coincidencias en esta página: {}", matches.len()));
            ScrollArea::vertical().show(ui, |ui| {
                for m in matches {
                    if ui.button(&m.text).clicked() {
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
                ui.heading(match item.kind {
                    OverlayKind::TextBox => "Propiedades del texto",
                    OverlayKind::Whiteout => "Propiedades del tapado",
                });
                ui.separator();

                if item.kind == OverlayKind::TextBox {
                    ui.label("Contenido:");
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

                    ui.label("Fuente:");
                    egui::ComboBox::from_id_salt("insp_font")
                        .selected_text(item.font.display_label())
                        .width(f32::INFINITY)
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

                    ui.horizontal(|ui| {
                        ui.label("Tamaño (pt):");
                        if ui
                            .add(
                                egui::DragValue::new(&mut item.font_size)
                                    .range(5.0..=72.0)
                                    .speed(0.25),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("Alineación:");
                        for a in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
                            if ui.selectable_value(&mut item.align, a, a.label()).changed() {
                                changed = true;
                            }
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("Color texto:");
                        if ui.color_edit_button_srgb(&mut item.text_color).changed() {
                            changed = true;
                        }
                        let mut opacity_pct = (item.text_alpha * 100.0).round();
                        ui.label("Opacidad:");
                        if ui
                            .add(
                                egui::DragValue::new(&mut opacity_pct)
                                    .range(5.0..=100.0)
                                    .suffix("%")
                                    .speed(1.0),
                            )
                            .changed()
                        {
                            item.text_alpha = (opacity_pct / 100.0).clamp(0.05, 1.0);
                            changed = true;
                        }
                    });

                    ui.separator();
                    ui.label("Tapado del fondo:");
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
                            "Solo texto original (no tapa bordes)",
                        )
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
                    ui.horizontal(|ui| {
                        ui.label("Color tapado:");
                        if ui.color_edit_button_srgb(&mut item.bg_color).changed() {
                            changed = true;
                        }
                    });
                }

                ui.separator();
                ui.label("Posición y tamaño (pt):");
                egui::Grid::new("rect_grid").num_columns(2).show(ui, |ui| {
                    ui.label("X:");
                    if ui.add(egui::DragValue::new(&mut item.x).speed(0.5)).changed() {
                        changed = true;
                    }
                    ui.label("Y:");
                    if ui.add(egui::DragValue::new(&mut item.y).speed(0.5)).changed() {
                        changed = true;
                    }
                    ui.label("Ancho:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut item.width)
                                .range(10.0..=2000.0)
                                .speed(0.5),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Alto:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut item.height)
                                .range(8.0..=2000.0)
                                .speed(0.5),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("📋 Duplicar").clicked() {
                        duplicate = true;
                    }
                    if ui.button("🗑 Eliminar").clicked() {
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
            ui.heading("Campo de formulario");
            ui.separator();
            ui.label(RichText::new(&field.name).strong());
            ui.label(format!("Página {}", field.page_index + 1));
            ui.add_space(6.0);

            let prev_snap = self.snapshot();
            let field_mut = &mut self.form_fields[field_idx];
            let changed = match &field_mut.kind {
                FormFieldKind::Text => {
                    ui.label("Valor:");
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
            ui.heading("Texto seleccionado");
            ui.separator();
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
                if ui.button("📋 Copiar al portapapeles").clicked() {
                    self.copy_selected_text_to_clipboard(&ctx);
                }
            }
            return;
        }

        ui.heading("Estilo por defecto");
        ui.separator();
        ui.label("Fuente al añadir texto:");
        egui::ComboBox::from_id_salt("def_font")
            .selected_text(self.default_font.display_label())
            .width(f32::INFINITY)
            .show_ui(ui, |ui| {
                for f in &self.available_fonts {
                    ui.selectable_value(&mut self.default_font, f.clone(), f.display_label());
                }
            });
        ui.horizontal(|ui| {
            ui.label("Tamaño (pt):");
            ui.add(
                egui::DragValue::new(&mut self.default_font_size)
                    .range(5.0..=72.0)
                    .speed(0.5),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Color:");
            ui.color_edit_button_srgb(&mut self.default_text_color);
        });
        ui.checkbox(&mut self.default_whiteout_bg, "Tapar fondo con blanco");
        ui.separator();
        ui.label(
            RichText::new(
                "Consejo:\n• \"Editar texto del PDF\" detecta automáticamente fuente, cursiva/negrita, tamaño y color.\n• Solo tapa el texto original para no tapar bordes ni mover columnas vecinas.\n• Ctrl + Rueda para zoom.",
            )
            .size(11.5)
            .weak(),
        );
    }

    fn show_canvas(&mut self, ui: &mut egui::Ui) {
        if self.renderer.is_none() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.heading("Editor de PDF en Rust");
                    ui.add_space(8.0);
                    ui.label(
                        "Abre un PDF existente, arrastra un archivo aquí, o crea uno de prueba.",
                    );
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui.button("📂 Abrir archivo PDF...").clicked() {
                            self.open_pdf_dialog();
                        }
                        if ui.button("📝 Crear PDF de muestra").clicked() {
                            self.create_and_open_sample();
                        }
                    });
                });
            });
            return;
        }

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
                        ui.add_space(16.0);
                        let (page_rect, response) =
                            ui.allocate_exact_size(display_size, Sense::click_and_drag());
                        let painter = ui.painter_at(page_rect.expand(8.0));

                        painter.rect_filled(
                            page_rect.translate(Vec2::new(3.0, 4.0)),
                            CornerRadius::ZERO,
                            Color32::from_black_alpha(35),
                        );
                        painter.rect_filled(page_rect, CornerRadius::ZERO, Color32::WHITE);

                        if let Some(tid) = tex_id {
                            painter.image(
                                tid,
                                page_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }

                        painter.rect_stroke(
                            page_rect,
                            CornerRadius::ZERO,
                            Stroke::new(1.0, Color32::from_gray(190)),
                            StrokeKind::Outside,
                        );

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

                        self.show_inline_editors(&ctx, page_rect, page_idx, zoom);
                        ui.add_space(24.0);
                    });
                });
            });
    }

    fn draw_form_fields_on_canvas(
        &self,
        painter: &egui::Painter,
        page_rect: Rect,
        page_idx: usize,
        zoom: f32,
    ) {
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
                    Color32::from_rgba_unmultiplied(245, 249, 255, 235),
                );
            } else {
                painter.rect_filled(
                    r,
                    CornerRadius::same(2),
                    Color32::from_rgba_unmultiplied(37, 99, 235, 22),
                );
            }

            let stroke_color = if is_sel {
                Color32::from_rgb(37, 99, 235)
            } else {
                Color32::from_rgba_unmultiplied(37, 99, 235, 110)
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
                    Stroke::new(1.5, Color32::from_rgb(37, 99, 235)),
                    StrokeKind::Outside,
                );
                for handle in resize_handle_rects(r) {
                    painter.rect_filled(handle.1, CornerRadius::same(1), Color32::WHITE);
                    painter.rect_stroke(
                        handle.1,
                        CornerRadius::same(1),
                        Stroke::new(1.2, Color32::from_rgb(37, 99, 235)),
                        StrokeKind::Inside,
                    );
                }
            } else if item.kind == OverlayKind::Whiteout && item.bg_color == [255, 255, 255] {
                painter.rect_stroke(
                    r,
                    CornerRadius::ZERO,
                    Stroke::new(0.8, Color32::from_rgba_unmultiplied(160, 160, 160, 140)),
                    StrokeKind::Inside,
                );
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
                Color32::from_rgba_unmultiplied(79, 70, 229, 28),
            );
            painter.rect_stroke(
                r,
                CornerRadius::same(2),
                Stroke::new(1.4, Color32::from_rgb(79, 70, 229)),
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
                Stroke::new(1.0, Color32::from_rgb(37, 99, 235)),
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
                        Color32::from_rgba_unmultiplied(37, 99, 235, 65),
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
                        Color32::from_rgba_unmultiplied(255, 255, 255, 200),
                    );
                    painter.rect_stroke(
                        preview,
                        CornerRadius::ZERO,
                        Stroke::new(1.5, Color32::from_rgb(37, 99, 235)),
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
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let o = &mut self.overlays[pos];
                    let font = egui_font_id(&o.font, o.font_size * zoom);
                    let alpha_u8 = (o.text_alpha * 255.0).round().clamp(10.0, 255.0) as u8;
                    let resp = ui.add_sized(
                        item_rect.size().max(Vec2::new(110.0, 22.0)),
                        egui::TextEdit::multiline(&mut o.text)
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
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let f = &mut self.form_fields[field_idx];
                    match &f.kind {
                        FormFieldKind::Text => {
                            let font = FontId::proportional((f.font_size * zoom).max(10.0));
                            let edit = if f.multiline {
                                egui::TextEdit::multiline(&mut f.value).font(font)
                            } else {
                                egui::TextEdit::singleline(&mut f.value).font(font)
                            };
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
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcuts(&ctx);

        let file_label = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Sin archivo");
        let dirty_mark = if self.dirty { " *" } else { "" };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "Editor PDF Rust — {file_label}{dirty_mark}"
        )));

        egui::Panel::top("toolbar")
            .min_size(64.0)
            .resizable(false)
            .show(ui, |ui| {
                self.show_toolbar(ui);
            });

        egui::Panel::bottom("status_bar")
            .exact_size(26.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(err) = &self.error_msg {
                        ui.colored_label(Color32::from_rgb(200, 30, 30), format!("⚠ {err}"));
                    } else {
                        ui.label(&self.status_msg);
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Campos: {} | Ediciones: {}",
                                self.form_fields.len(),
                                self.overlays.len()
                            ))
                            .weak()
                            .size(11.5),
                        );
                    });
                });
            });

        egui::Panel::left("left_panel")
            .default_size(255.0)
            .min_size(205.0)
            .show(ui, |ui| {
                self.show_left_panel(ui);
            });

        egui::Panel::right("right_panel")
            .default_size(265.0)
            .min_size(215.0)
            .show(ui, |ui| {
                self.show_right_inspector(ui);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            self.show_canvas(ui);
        });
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

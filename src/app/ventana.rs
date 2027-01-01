//! Marco de la ventana: barra de título, herramientas, riel, barra flotante y estado.

use super::{LeftTab, PdfEditorApp};
use crate::componentes as c;
use crate::iconos::Icono;
use crate::model::{CoverMode, OverlayKind, ToolMode};
use crate::tema::{self, Paleta};
use eframe::egui::{
    self, Align, Align2, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect,
    ResizeDirection, RichText, Sense, Shadow, Stroke, Ui, UiBuilder, Vec2, ViewportCommand,
    Role, WidgetInfo,
};

/// Ancho a partir del cual caben las herramientas con texto.
const ANCHO_COMPLETO: f32 = 1200.0;

const HERRAMIENTAS: [(ToolMode, Icono, &str, &str); 5] = [
    (
        ToolMode::Select,
        Icono::Mover,
        "Rellenar / Mover",
        "Rellenar formularios o mover/editar cajas",
    ),
    (
        ToolMode::CopyText,
        Icono::Copiar,
        "Copiar texto",
        "Selecciona texto del PDF y cópialo con Ctrl+C",
    ),
    (
        ToolMode::EditExistingText,
        Icono::Editar,
        "Editar texto del PDF",
        "Clic sobre una celda o línea de texto para editarla con la misma fuente sin mover lo de al lado",
    ),
    (
        ToolMode::AddText,
        Icono::AnadirTexto,
        "Añadir texto",
        "Clic o arrastra para añadir texto nuevo",
    ),
    (
        ToolMode::Whiteout,
        Icono::TaparZona,
        "Tapar zona",
        "Arrastra para cubrir contenido con color sólido",
    ),
];

impl PdfEditorApp {
    pub(super) fn show_title_bar(&mut self, ui: &mut Ui, archivo: &str) {
        let p = Paleta::actual(ui.ctx());
        let barra = ui.max_rect();
        let maximizada = ui.input(|i| i.viewport().maximized.unwrap_or(false));

        let arrastre = ui.interact(barra, ui.scope_id().with("arrastre"), Sense::click_and_drag());
        if arrastre.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximizada));
        } else if arrastre.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let icono = Rect::from_center_size(
            egui::pos2(barra.left() + 23.0, barra.center().y),
            Vec2::splat(18.0),
        );
        egui::Image::new(egui::include_image!("../../assets/icono-app/icono.svg")).paint_at(ui, icono);

        let nombre = ui.painter().text(
            egui::pos2(icono.right() + 10.0, barra.center().y),
            Align2::LEFT_CENTER,
            "Editor PDF",
            FontId::new(13.0, tema::inter_semibold()),
            p.texto,
        );
        let zona_archivo = Rect::from_min_max(
            egui::pos2(nombre.right() + 10.0, barra.top()),
            egui::pos2(barra.right() - 3.0 * 46.0 - 10.0, barra.bottom()),
        );
        ui.painter().with_clip_rect(zona_archivo).text(
            zona_archivo.left_center(),
            Align2::LEFT_CENTER,
            archivo,
            FontId::proportional(13.0),
            p.tenue,
        );

        let botones = [
            (Icono::Cerrar, "Cerrar", ViewportCommand::Close),
            (
                Icono::Maximizar,
                if maximizada { "Restaurar" } else { "Maximizar" },
                ViewportCommand::Maximized(!maximizada),
            ),
            (Icono::Minimizar, "Minimizar", ViewportCommand::Minimized(true)),
        ];
        for (i, (icono, texto, orden)) in botones.into_iter().enumerate() {
            let r = Rect::from_min_size(
                egui::pos2(barra.right() - 46.0 * (i as f32 + 1.0), barra.top()),
                Vec2::new(46.0, barra.height()),
            );
            let resp = ui.interact(r, ui.scope_id().with(("ventana", i)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, texto));
            let cerrar = i == 0;
            let mut color = p.texto2;
            if resp.hovered() {
                let fondo = if cerrar { p.error } else { p.hundido };
                ui.painter().rect_filled(r, CornerRadius::ZERO, fondo);
                if cerrar {
                    color = p.paneles;
                }
            }
            icono.pintar(ui, r, color, 14.0);
            if resp.clicked() {
                ui.ctx().send_viewport_cmd(orden);
            }
        }
    }

    /// La ventana no tiene marco del sistema: los bordes se redimensionan desde aquí.
    pub(super) fn handle_window_resize(ctx: &egui::Context) {
        const MARGEN: f32 = 5.0;
        let (pos, maximizada, pulsado, abajo) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let Some(pos) = pos else { return };
        if maximizada || (abajo && !pulsado) {
            return;
        }
        let v = ctx.content_rect();
        let (izq, der) = (pos.x <= v.left() + MARGEN, pos.x >= v.right() - MARGEN);
        let (arr, aba) = (pos.y <= v.top() + MARGEN, pos.y >= v.bottom() - MARGEN);
        let (dir, cursor) = match (izq, der, arr, aba) {
            (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
            (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
            (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
            (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
            (true, ..) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
            (_, true, ..) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
            (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
            (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
            _ => return,
        };
        ctx.set_cursor_icon(cursor);
        if pulsado {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }

    pub(super) fn show_toolbar(&mut self, ui: &mut Ui) {
        let hay_doc = self.renderer.is_some();
        let barra = ui.max_rect();
        let compacto = barra.width() < ANCHO_COMPLETO;

        let izquierda = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(barra)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    if c::boton_secundario(ui, Some(Icono::Abrir), "Abrir", 0.0)
                        .on_hover_text("Ctrl+O")
                        .clicked()
                    {
                        self.open_pdf_dialog();
                    }
                    ui.add_enabled_ui(hay_doc, |ui| {
                        let (guardar, flecha) = c::boton_guardar(ui);
                        if guardar.on_hover_text("Ctrl+S").clicked() {
                            self.save_pdf(false);
                        }
                        egui::Popup::menu(&flecha).show(|ui| {
                            if ui
                                .add(egui::Button::new("Guardar como…").shortcut_text("Ctrl+Mayús+S"))
                                .clicked()
                            {
                                self.save_pdf(true);
                            }
                        });
                        flecha.on_hover_text("Más opciones de guardado");
                    });
                    if c::boton_icono(ui, Icono::Imprimir, "Imprimir (Ctrl+P)", hay_doc, 34.0).clicked() {
                        self.print_current_document();
                    }
                    c::separador(ui);
                    let puede = !self.undo_stack.is_empty();
                    if c::boton_icono(ui, Icono::Deshacer, "Deshacer (Ctrl+Z)", puede, 34.0).clicked() {
                        self.undo();
                    }
                    let puede = !self.redo_stack.is_empty();
                    if c::boton_icono(ui, Icono::Rehacer, "Rehacer (Ctrl+Y)", puede, 34.0).clicked() {
                        self.redo();
                    }
                    ui.min_rect().right()
                },
            )
            .inner;

        let ancho_tema = 106.0;
        let zona_tema = Rect::from_min_max(
            egui::pos2(barra.right() - ancho_tema, barra.center().y - 18.0),
            egui::pos2(barra.right(), barra.center().y + 18.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(zona_tema), |ui| {
            c::selector_tema(ui, &mut self.pref_tema);
        });

        // Se centra con el ancho medido en el fotograma anterior.
        let id = ui.scope_id().with(("ancho_herramientas", compacto));
        let medido = ui.data(|d| d.get_temp::<f32>(id));
        let ancho = medido.unwrap_or(if compacto { 230.0 } else { 712.0 });
        let max_x = zona_tema.left() - 12.0 - ancho;
        let x = (barra.center().x - ancho * 0.5).min(max_x).max(izquierda + 12.0);
        let zona = Rect::from_min_size(
            egui::pos2(x, barra.center().y - 20.0),
            Vec2::new(ancho.max(10.0), 40.0),
        );
        let real = ui
            .scope_builder(UiBuilder::new().max_rect(zona), |ui| {
                c::grupo_herramientas(ui, &mut self.tool, &HERRAMIENTAS, compacto);
            })
            .response
            .rect
            .width();
        if medido.is_none_or(|m| (m - real).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, real));
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn show_rail(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            for (tab, icono, nombre, contador) in [
                (LeftTab::FormFields, Icono::Formularios, "Formularios", 0),
                (LeftTab::Overlays, Icono::Ediciones, "Ediciones", self.overlays.len()),
                (LeftTab::Search, Icono::Buscar, "Buscar (Ctrl+F)", 0),
            ] {
                if c::boton_riel(ui, icono, nombre, self.left_tab == tab, contador).clicked() {
                    self.left_tab = tab;
                    self.focus_search = tab == LeftTab::Search;
                }
            }
        });
    }

    pub(super) fn go_to_page(&mut self, pagina: usize) {
        self.current_page = pagina;
        self.inline_edit_overlay_id = None;
        self.inline_edit_field_idx = None;
        self.copy_selection_rect = None;
    }

    /// Página y zoom, flotando abajo al centro del lienzo.
    pub(super) fn show_floating_bar(&mut self, ctx: &egui::Context, lienzo: Rect) {
        let p = Paleta::actual(ctx);
        egui::Area::new(egui::Id::unique("barra_pagina_zoom"))
            .order(egui::Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(egui::pos2(lienzo.center().x, lienzo.bottom() - 20.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.paneles)
                    .stroke(Stroke::new(1.0, p.borde))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(5))
                    .shadow(Shadow { offset: [0, 8], blur: 24, spread: 0, color: p.sombra })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.spacing_mut().interact_size.y = 32.0;
                        ui.horizontal(|ui| {
                            let pag = self.current_page;
                            if c::boton_icono(ui, Icono::Anterior, "Página anterior", pag > 0, 32.0).clicked() {
                                self.go_to_page(pag - 1);
                            }
                            numero(ui, &format!("{} / {}", pag + 1, self.page_count.max(1)), 64.0);
                            let hay = pag + 1 < self.page_count;
                            if c::boton_icono(ui, Icono::Siguiente, "Página siguiente", hay, 32.0).clicked() {
                                self.go_to_page(pag + 1);
                            }
                            c::separador(ui);
                            if c::boton_icono(ui, Icono::Menos, "Alejar (Ctrl + -)", true, 32.0).clicked() {
                                self.zoom = (self.zoom - 0.15).clamp(0.25, 4.0);
                            }
                            numero(ui, &format!("{:.0} %", self.zoom * 100.0), 56.0);
                            if c::boton_icono(ui, Icono::Mas, "Acercar (Ctrl + +)", true, 32.0).clicked() {
                                self.zoom = (self.zoom + 0.15).clamp(0.25, 4.0);
                            }
                            c::separador(ui);
                            ui.spacing_mut().button_padding.x = 10.0;
                            let boton = egui::Button::image_and_text(
                                Icono::Ajustar.imagen_de(p.texto, 15.0),
                                RichText::new("100 %").size(12.0).family(tema::inter_medio()),
                            )
                            .fill(p.hundido)
                            .stroke(Stroke::NONE)
                            .min_size(Vec2::new(0.0, 32.0));
                            if ui.add(boton).on_hover_text("Restablecer (Ctrl + 0)").clicked() {
                                self.zoom = 1.0;
                            }
                        });
                    });
            });
    }

    /// Botón para recuperar el panel de propiedades cuando está oculto.
    pub(super) fn show_inspector_toggle(&mut self, ctx: &egui::Context, lienzo: Rect) {
        let p = Paleta::actual(ctx);
        egui::Area::new(egui::Id::unique("mostrar_propiedades"))
            .order(egui::Order::Foreground)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(lienzo.right_top() + Vec2::new(-16.0, 14.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.paneles)
                    .stroke(Stroke::new(1.0, p.borde))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(2))
                    .show(ui, |ui| {
                        if c::boton_icono(ui, Icono::Anterior, "Mostrar propiedades", true, 32.0).clicked() {
                            self.inspector_open = true;
                        }
                    });
            });
    }

    /// Chip oscuro encima de la caja seleccionada.
    pub(super) fn draw_selection_chip(&self, pintor: &egui::Painter, page_rect: Rect, lienzo: Rect) {
        let Some(item) = self
            .selected_overlay_id
            .and_then(|id| self.overlays.iter().find(|o| o.id == id))
            .filter(|o| o.page_index == self.current_page)
        else {
            return;
        };
        let p = Paleta::actual(pintor.ctx());
        let caja = super::pdf_to_screen_rect(
            page_rect,
            [item.x, item.y, item.width, item.height],
            self.zoom,
        );
        let (principal, detalle) = match item.kind {
            OverlayKind::TextBox => (
                format!("{} · {:.1} pt", item.font.display_label(), item.font_size),
                match item.cover_mode {
                    CoverMode::OriginalTextOnly(_) => "Solo se tapa el texto original".to_owned(),
                    CoverMode::FullBox => "Se tapa toda la caja".to_owned(),
                    CoverMode::None => "Sin tapado".to_owned(),
                },
            ),
            OverlayKind::Whiteout => (
                "Zona tapada".to_owned(),
                format!("{:.0} × {:.0} pt", item.width, item.height),
            ),
        };
        let fuente = FontId::new(12.0, tema::inter_medio());
        let g1 = pintor.layout_no_wrap(principal, fuente, p.sobre_inverso);
        let g2 = pintor.layout_no_wrap(detalle, FontId::proportional(12.0), p.sobre_inverso);
        let tam = Vec2::new(g1.size().x + g2.size().x + 17.0 + 20.0, 27.0);
        let limites = lienzo.shrink(8.0);
        let mut y = caja.top() - 12.0 - tam.y;
        if y < limites.top() {
            y = caja.bottom() + 12.0;
        }
        let x = (caja.right() + 5.0 - tam.x)
            .min(limites.right() - tam.x)
            .max(limites.left());
        let chip = Rect::from_min_size(Pos2::new(x, y), tam);
        pintor.rect_filled(chip, CornerRadius::same(8), p.inverso);
        let linea = chip.left() + 10.0 + g1.size().x + 8.0;
        let (y1, y2) = (chip.center().y - g1.size().y * 0.5, chip.center().y - g2.size().y * 0.5);
        pintor.galley(Pos2::new(chip.left() + 10.0, y1), g1, p.sobre_inverso);
        pintor.vline(
            linea,
            chip.shrink(7.0).y_range(),
            Stroke::new(1.0, p.sobre_inverso.gamma_multiply(0.5)),
        );
        pintor.galley(Pos2::new(linea + 9.0, y2), g2, p.sobre_inverso);
    }

    pub(super) fn show_status_bar(&self, ui: &mut Ui) {
        let p = Paleta::actual(ui.ctx());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let dato = |t: String| RichText::new(t).monospace().size(11.5).color(p.tenue);
            if self.dirty {
                ui.label(dato("Sin guardar".to_owned()));
            }
            ui.label(dato(format!("Ediciones {}", self.overlays.len())));
            ui.label(dato(format!("Campos {}", self.form_fields.len())));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (texto, punto, color) = match &self.error_msg {
                    Some(err) => (err, p.error, p.error),
                    None => (&self.status_msg, p.acento, p.texto2),
                };
                let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.5, punto);
                ui.add(egui::Label::new(RichText::new(texto).size(12.0).color(color)).truncate());
            });
        });
    }

    pub(super) fn show_welcome(&mut self, ui: &mut Ui) {
        let p = Paleta::actual(ui.ctx());
        let zona = Rect::from_center_size(ui.max_rect().center(), Vec2::new(360.0, 330.0));
        ui.scope_builder(UiBuilder::new().max_rect(zona), |ui| {
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Image::new(egui::include_image!("../../assets/icono-app/icono.svg"))
                        .fit_to_exact_size(Vec2::splat(88.0)),
                );
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Abre un PDF para empezar")
                        .size(20.0)
                        .family(tema::inter_semibold()),
                );
                ui.label(
                    RichText::new("También puedes arrastrar un archivo a esta ventana.").color(p.tenue),
                );
                ui.add_space(16.0);
                if c::boton_primario(ui, Icono::Abrir, "Abrir archivo PDF…").clicked() {
                    self.open_pdf_dialog();
                }
                ui.add_space(4.0);
                if c::boton_secundario(ui, Some(Icono::Editar), "Crear PDF de muestra", 0.0).clicked() {
                    self.create_and_open_sample();
                }
            });
        });
    }
}

fn numero(ui: &mut Ui, texto: &str, ancho: f32) {
    let p = Paleta::actual(ui.ctx());
    let (r, _) = ui.allocate_exact_size(Vec2::new(ancho, 32.0), Sense::hover());
    ui.painter().text(r.center(), Align2::CENTER_CENTER, texto, FontId::monospace(12.0), p.texto);
}

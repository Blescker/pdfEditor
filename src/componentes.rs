//! Piezas de interfaz del rediseño. Usan `tema::Paleta::actual`, así que
//! cambian solas al pasar de claro a oscuro.

use crate::iconos::Icono;
use crate::tema::{Paleta, PreferenciaTema, aplicar_preferencia, inter_medio, inter_semibold};
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Role, WidgetInfo,
    text::{LayoutJob, TextWrapping},
};

/// Botón con fondos propios para reposo, cursor encima y pulsado.
fn boton_con_fondo(ui: &mut Ui, boton: Button<'_>, reposo: Color32, encima: Color32, borde: Stroke) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (estado, fondo) in [
            (&mut w.inactive, reposo),
            (&mut w.hovered, encima),
            (&mut w.active, encima),
            (&mut w.open, encima),
        ] {
            estado.weak_bg_fill = fondo;
            estado.bg_stroke = borde;
        }
        ui.add(boton)
    })
    .inner
}

/// Acción principal: fondo naranja.
pub fn boton_primario(ui: &mut Ui, icono: Icono, texto: &str) -> Response {
    boton_acento(ui, Some(icono), texto, CornerRadius::same(8))
}

fn boton_acento(ui: &mut Ui, icono: Option<Icono>, texto: &str, radio: CornerRadius) -> Response {
    let p = Paleta::actual(ui.ctx());
    let boton = match icono {
        Some(i) if !texto.is_empty() => Button::image_and_text(
            i.imagen(p.sobre_acento),
            RichText::new(texto).color(p.sobre_acento).family(inter_semibold()),
        ),
        Some(i) => Button::image(i.imagen_de(p.sobre_acento, 14.0)),
        None => Button::new(texto),
    };
    boton_con_fondo(
        ui,
        boton.corner_radius(radio).min_size(Vec2::new(0.0, 34.0)),
        p.acento,
        p.acento.lerp_to_gamma(p.texto, 0.14),
        Stroke::NONE,
    )
}

/// Guardar con flecha de opciones. Devuelve (botón, flecha).
pub fn boton_guardar(ui: &mut Ui) -> (Response, Response) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let guardar = boton_acento(
            ui,
            Some(Icono::Guardar),
            "Guardar",
            CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 },
        );
        ui.spacing_mut().button_padding.x = 8.0;
        let flecha = boton_acento(
            ui,
            Some(Icono::FlechaAbajo),
            "",
            CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 },
        );
        (guardar, flecha)
    })
    .inner
}

/// Botón con borde fino.
pub fn boton_secundario(ui: &mut Ui, icono: Option<Icono>, texto: &str, ancho: f32) -> Response {
    let p = Paleta::actual(ui.ctx());
    let etiqueta = RichText::new(texto).family(inter_medio());
    let boton = match icono {
        Some(i) => Button::image_and_text(i.imagen(p.texto), etiqueta),
        None => Button::new(etiqueta),
    };
    let boton = boton.corner_radius(CornerRadius::same(8)).min_size(Vec2::new(0.0, 34.0));
    if ancho > 0.0 {
        ui.add_sized(Vec2::new(ancho, 34.0), boton)
    } else {
        ui.add(boton)
    }
}

/// Botón solo de icono (Imprimir, Deshacer, zoom...), siempre con tooltip.
pub fn boton_icono(ui: &mut Ui, icono: Icono, descripcion: &str, activo: bool, lado: f32) -> Response {
    let p = Paleta::actual(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(
        Vec2::splat(lado),
        if activo { Sense::click() } else { Sense::hover() },
    );
    r.widget_info(|| WidgetInfo::labeled(Role::Button, activo, descripcion));
    if activo && (r.hovered() || r.has_focus()) {
        let fondo = if r.is_pointer_button_down_on() { p.suave } else { p.hundido };
        ui.painter().rect_filled(rect, CornerRadius::same(8), fondo);
    }
    let color = if activo { p.texto2 } else { p.deshabilitado };
    icono.pintar(ui, rect, color, if lado < 34.0 { 16.0 } else { 18.0 });
    r.on_hover_text(descripcion)
}

/// Separador vertical corto de las barras.
pub fn separador(ui: &mut Ui) {
    let p = Paleta::actual(ui.ctx());
    let (r, _) = ui.allocate_exact_size(Vec2::new(9.0, 22.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, p.borde));
}

fn marco_grupo(p: &Paleta) -> Frame {
    Frame::new()
        .fill(p.hundido)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(3))
}

/// Grupo segmentado de herramientas: (valor, icono, etiqueta, ayuda).
/// En modo compacto solo se ven los iconos y la etiqueta pasa al tooltip.
pub fn grupo_herramientas<T: Copy + PartialEq>(
    ui: &mut Ui,
    actual: &mut T,
    herramientas: &[(T, Icono, &str, &str)],
    compacto: bool,
) {
    let p = Paleta::actual(ui.ctx());
    marco_grupo(p).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for &(valor, icono, etiqueta, ayuda) in herramientas {
                let on = *actual == valor;
                let imagen = icono.imagen(if on { p.acento } else { p.texto2 });
                let boton = if compacto {
                    Button::image(imagen)
                } else {
                    let color = if on { p.texto } else { p.texto2 };
                    Button::image_and_text(
                        imagen,
                        RichText::new(etiqueta).color(color).family(inter_medio()),
                    )
                };
                let (reposo, encima, borde) = if on {
                    (p.paneles, p.paneles, Stroke::new(1.0, p.borde))
                } else {
                    (Color32::TRANSPARENT, p.borde, Stroke::NONE)
                };
                let boton = boton.corner_radius(CornerRadius::same(7)).min_size(Vec2::new(0.0, 34.0));
                let r = boton_con_fondo(ui, boton, reposo, encima, borde);
                r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, etiqueta));
                let ayuda = if compacto { format!("{etiqueta}\n{ayuda}") } else { ayuda.to_owned() };
                if r.on_hover_text(ayuda).clicked() {
                    *actual = valor;
                }
            }
        });
    });
}

/// Selector Claro / Oscuro / Sistema. Aplica el tema al instante.
pub fn selector_tema(ui: &mut Ui, pref: &mut PreferenciaTema) {
    let p = Paleta::actual(ui.ctx());
    marco_grupo(p).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            for (valor, icono, texto) in [
                (PreferenciaTema::Claro, Icono::Sol, "Tema claro"),
                (PreferenciaTema::Oscuro, Icono::Luna, "Tema oscuro"),
                (PreferenciaTema::Sistema, Icono::Sistema, "Seguir al sistema"),
            ] {
                let on = *pref == valor;
                let (rect, r) = ui.allocate_exact_size(Vec2::new(32.0, 30.0), Sense::click());
                r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, texto));
                if on || r.hovered() {
                    let fondo = if on { p.paneles } else { p.borde };
                    ui.painter().rect_filled(rect, CornerRadius::same(7), fondo);
                }
                icono.pintar(ui, rect, if on { p.acento } else { p.texto2 }, 17.0);
                if r.on_hover_text(format!("{texto} (Ctrl+Mayús+T alterna)")).clicked() && !on {
                    *pref = valor;
                    aplicar_preferencia(ui.ctx(), valor);
                }
            }
        });
    });
}

/// Opciones de texto del mismo ancho (alineación). Devuelve `true` si cambió.
pub fn grupo_opciones<T: Copy + PartialEq>(ui: &mut Ui, actual: &mut T, opciones: &[(T, &str)]) -> bool {
    let p = Paleta::actual(ui.ctx());
    let mut cambio = false;
    marco_grupo(p).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let n = opciones.len() as f32;
        let ancho = ((ui.available_width() - 2.0 * (n - 1.0)) / n).floor();
        ui.horizontal(|ui| {
            for &(valor, texto) in opciones {
                let on = *actual == valor;
                let (rect, r) = ui.allocate_exact_size(Vec2::new(ancho, 28.0), Sense::click());
                r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, texto));
                if on || r.hovered() {
                    let fondo = if on { p.paneles } else { p.borde };
                    ui.painter().rect_filled(rect, CornerRadius::same(7), fondo);
                }
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    texto,
                    FontId::new(12.0, inter_medio()),
                    if on { p.texto } else { p.texto2 },
                );
                if r.clicked() && !on {
                    *actual = valor;
                    cambio = true;
                }
            }
        });
    });
    cambio
}

/// Botón 44 × 44 del riel, con contador opcional.
pub fn boton_riel(ui: &mut Ui, icono: Icono, nombre: &str, activo: bool, contador: usize) -> Response {
    let p = Paleta::actual(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, activo, nombre));
    if activo || r.hovered() {
        let fondo = if activo { p.suave } else { p.hundido };
        ui.painter().rect_filled(rect, CornerRadius::same(10), fondo);
    }
    icono.pintar(ui, rect, if activo { p.sobre_suave } else { p.texto2 }, 20.0);
    if contador > 0 {
        let texto = if contador > 99 { "99+".to_owned() } else { contador.to_string() };
        let g = ui
            .painter()
            .layout_no_wrap(texto, FontId::new(10.0, inter_semibold()), p.sobre_acento);
        let ancho = (g.size().x + 8.0).max(16.0);
        let insignia = Rect::from_min_size(
            egui::pos2(rect.right() - 5.0 - ancho, rect.top() + 5.0),
            Vec2::new(ancho, 16.0),
        );
        ui.painter().rect_filled(insignia, CornerRadius::same(8), p.acento);
        ui.painter().galley(insignia.center() - g.size() * 0.5, g, p.sobre_acento);
    }
    r.on_hover_text(nombre)
}

fn linea_recortada(ui: &Ui, texto: &str, fuente: FontId, color: Color32, ancho: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(texto.replace('\n', " "), fuente, color);
    job.wrap = TextWrapping::truncate_at_width(ancho);
    ui.painter().layout_job(job)
}

/// Fila de la lista de ediciones. Devuelve (fila, papelera).
pub fn fila_edicion(ui: &mut Ui, icono: Icono, titulo: &str, detalle: &str, activa: bool) -> (Response, Response) {
    let p = Paleta::actual(ui.ctx());
    let (rect, fila) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), Sense::click());
    fila.widget_info(|| WidgetInfo::selected(Role::Button, true, activa, titulo));
    let zona_papelera = Rect::from_center_size(
        egui::pos2(rect.right() - 22.0, rect.center().y),
        Vec2::splat(28.0),
    );
    let papelera = ui.interact(zona_papelera, fila.id.with("papelera"), Sense::click());
    papelera.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Quitar edición"));

    let pintor = ui.painter();
    if activa || fila.hovered() || papelera.hovered() {
        let fondo = if activa { p.suave } else { p.barras };
        pintor.rect_filled(rect, CornerRadius::same(9), fondo);
    }
    let cuadro = Rect::from_center_size(
        egui::pos2(rect.left() + 23.0, rect.center().y),
        Vec2::splat(30.0),
    );
    pintor.rect_filled(cuadro, CornerRadius::same(8), if activa { p.paneles } else { p.hundido });
    icono.pintar(ui, cuadro, if activa { p.acento } else { p.texto2 }, 16.0);

    let x = cuadro.right() + 10.0;
    let ancho = zona_papelera.left() - 6.0 - x;
    let (c1, c2) = if activa { (p.sobre_suave, p.sobre_suave) } else { (p.texto, p.tenue) };
    let g1 = linea_recortada(ui, titulo, FontId::new(13.0, inter_semibold()), c1, ancho);
    let g2 = linea_recortada(ui, detalle, FontId::proportional(12.0), c2, ancho);
    let alto = g1.size().y + g2.size().y;
    let y = rect.center().y - alto * 0.5;
    let salto = g1.size().y;
    ui.painter().galley(egui::pos2(x, y), g1, c1);
    ui.painter().galley(egui::pos2(x, y + salto), g2, c2);

    if papelera.hovered() {
        ui.painter().rect_filled(zona_papelera, CornerRadius::same(7), p.borde);
    }
    let color = if activa { p.sobre_suave } else { p.tenue };
    Icono::Papelera.pintar(ui, zona_papelera, color, 15.0);
    (fila, papelera.on_hover_text("Quitar edición"))
}

/// Título de panel con una nota opcional a la derecha.
pub fn titulo_panel(ui: &mut Ui, titulo: &str, nota: &str) {
    let p = Paleta::actual(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(RichText::new(titulo).size(15.0).family(inter_semibold()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(nota).size(12.0).color(p.tenue));
        });
    });
}

/// Etiqueta pequeña encima de un control.
pub fn etiqueta(ui: &mut Ui, texto: &str) {
    let p = Paleta::actual(ui.ctx());
    ui.label(RichText::new(texto).size(12.0).color(p.texto2).family(inter_medio()));
}

/// Fila "etiqueta ........ control" del panel de propiedades.
pub fn propiedad<R>(ui: &mut Ui, texto: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        etiqueta(ui, texto);
        ui.with_layout(Layout::right_to_left(Align::Center), control).inner
    })
    .inner
}

/// Campo de una línea con icono; el borde se vuelve naranja con el foco.
pub fn campo_con_icono(ui: &mut Ui, icono: Icono, texto: &mut String, pista: &str) -> Response {
    let p = Paleta::actual(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    let fondo = ui.painter().add(Shape::Noop);
    let zona_icono = Rect::from_min_size(rect.min, Vec2::new(34.0, rect.height()));
    let zona_texto = Rect::from_min_max(
        egui::pos2(zona_icono.right(), rect.top() + 2.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 2.0),
    );
    let r = ui.put(
        zona_texto,
        egui::TextEdit::singleline(texto)
            .hint_text(RichText::new(pista).color(p.tenue))
            .frame(Frame::NONE)
            .align(Align2::LEFT_CENTER)
            .desired_width(f32::INFINITY),
    );
    let borde = if r.has_focus() { Stroke::new(1.5, p.acento) } else { Stroke::new(1.0, p.borde) };
    ui.painter().set(
        fondo,
        egui::epaint::RectShape::new(rect, CornerRadius::same(8), p.paneles, borde, StrokeKind::Inside),
    );
    icono.pintar(ui, zona_icono, if r.has_focus() { p.acento } else { p.tenue }, 16.0);
    r
}

/// Caja de borde punteado para estados vacíos.
pub fn caja_vacia(ui: &mut Ui, icono: Icono, titulo: &str, ayuda: &str) {
    let p = Paleta::actual(ui.ctx());
    let r = Frame::new()
        .inner_margin(Margin::symmetric(16, 20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(icono.imagen_de(p.tenue, 24.0));
                ui.label(RichText::new(titulo).family(inter_medio()));
                if !ayuda.is_empty() {
                    ui.label(RichText::new(ayuda).size(12.0).color(p.tenue));
                }
            });
        })
        .response
        .rect;
    rectangulo_punteado(ui.painter(), r.shrink(1.0), Stroke::new(1.0, p.borde_fuerte));
}

pub fn rectangulo_punteado(pintor: &egui::Painter, r: Rect, trazo: Stroke) {
    let puntos = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    pintor.extend(Shape::dashed_line(&puntos, trazo, 4.0, 3.0));
}

/// Tarjeta "Consejo" al pie del panel lateral.
pub fn consejo(ui: &mut Ui, texto: &str) {
    let p = Paleta::actual(ui.ctx());
    Frame::new()
        .fill(p.hundido)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(RichText::new("Consejo").size(12.0).family(inter_semibold()));
            ui.label(RichText::new(texto).size(12.0).color(p.texto2));
        });
}

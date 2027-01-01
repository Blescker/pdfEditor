//! Iconos de trazo del rediseño. Los SVG son blancos para poder teñirlos con `tint`.
//! Necesita `egui_extras` con la función "svg" y `egui_extras::install_image_loaders(&ctx)`.

use eframe::egui::{self, include_image, Color32, Image, ImageSource, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icono {
    Abrir,
    Ajustar,
    AnadirTexto,
    Anterior,
    Buscar,
    Cerrar,
    Copiar,
    Deshacer,
    Ediciones,
    Editar,
    FlechaAbajo,
    Formularios,
    Guardar,
    Imprimir,
    Luna,
    Mas,
    Maximizar,
    Menos,
    Minimizar,
    Mover,
    Papelera,
    Rehacer,
    Siguiente,
    Sistema,
    Sol,
    TaparZona,
}

impl Icono {
    pub fn fuente(self) -> ImageSource<'static> {
        match self {
            Icono::Abrir => include_image!("../assets/iconos/abrir.svg"),
            Icono::Ajustar => include_image!("../assets/iconos/ajustar.svg"),
            Icono::AnadirTexto => include_image!("../assets/iconos/anadir-texto.svg"),
            Icono::Anterior => include_image!("../assets/iconos/anterior.svg"),
            Icono::Buscar => include_image!("../assets/iconos/buscar.svg"),
            Icono::Cerrar => include_image!("../assets/iconos/cerrar.svg"),
            Icono::Copiar => include_image!("../assets/iconos/copiar.svg"),
            Icono::Deshacer => include_image!("../assets/iconos/deshacer.svg"),
            Icono::Ediciones => include_image!("../assets/iconos/ediciones.svg"),
            Icono::Editar => include_image!("../assets/iconos/editar.svg"),
            Icono::FlechaAbajo => include_image!("../assets/iconos/flecha-abajo.svg"),
            Icono::Formularios => include_image!("../assets/iconos/formularios.svg"),
            Icono::Guardar => include_image!("../assets/iconos/guardar.svg"),
            Icono::Imprimir => include_image!("../assets/iconos/imprimir.svg"),
            Icono::Luna => include_image!("../assets/iconos/luna.svg"),
            Icono::Mas => include_image!("../assets/iconos/mas.svg"),
            Icono::Maximizar => include_image!("../assets/iconos/maximizar.svg"),
            Icono::Menos => include_image!("../assets/iconos/menos.svg"),
            Icono::Minimizar => include_image!("../assets/iconos/minimizar.svg"),
            Icono::Mover => include_image!("../assets/iconos/mover.svg"),
            Icono::Papelera => include_image!("../assets/iconos/papelera.svg"),
            Icono::Rehacer => include_image!("../assets/iconos/rehacer.svg"),
            Icono::Siguiente => include_image!("../assets/iconos/siguiente.svg"),
            Icono::Sistema => include_image!("../assets/iconos/sistema.svg"),
            Icono::Sol => include_image!("../assets/iconos/sol.svg"),
            Icono::TaparZona => include_image!("../assets/iconos/tapar-zona.svg"),
        }
    }

    /// Imagen lista para usar en botones: 18 px y teñida del color dado.
    pub fn imagen(self, color: Color32) -> Image<'static> {
        self.imagen_de(color, 18.0)
    }

    pub fn imagen_de(self, color: Color32, lado: f32) -> Image<'static> {
        Image::new(self.fuente()).tint(color).fit_to_exact_size(Vec2::splat(lado))
    }

    /// Pinta el icono centrado en `rect`, sin reservar espacio.
    pub fn pintar(self, ui: &egui::Ui, rect: egui::Rect, color: Color32, lado: f32) {
        let r = egui::Rect::from_center_size(rect.center(), Vec2::splat(lado));
        self.imagen_de(color, lado).paint_at(ui, r);
    }
}

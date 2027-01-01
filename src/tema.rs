//! Tema "Tinta y resaltador" para el Editor PDF (egui / eframe).
//!
//! Uso básico, una sola vez al crear la app:
//!
//! ```ignore
//! tema::instalar(&cc.egui_ctx);
//! tema::aplicar_preferencia(&cc.egui_ctx, PreferenciaTema::Sistema);
//! ```
//!
//! Y en cada frame, para dibujar con los colores del tema activo:
//!
//! ```ignore
//! let p = tema::Paleta::actual(ctx);
//! ```
//!
//! Adaptado a egui 0.37, la versión del proyecto.

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, Shadow, Stroke,
    Theme, ThemePreference, Vec2, Visuals,
};
use std::sync::Arc;

/// Colores del tema. Los nombres son los mismos que en el mockup y la paleta.
#[derive(Clone, Copy, Debug)]
pub struct Paleta {
    /// Barra de título, riel de paneles y barra de estado.
    pub barras: Color32,
    /// Barra de herramientas, panel lateral, menús y ventanas.
    pub paneles: Color32,
    /// Fondo del grupo de herramientas, campos y chips.
    pub hundido: Color32,
    /// Fondo del lienzo detrás de la página.
    pub lienzo: Color32,
    pub borde: Color32,
    pub borde_fuerte: Color32,
    pub texto: Color32,
    pub texto2: Color32,
    pub tenue: Color32,
    pub deshabilitado: Color32,
    /// Naranja de resaltador: herramienta activa, selección y Guardar.
    pub acento: Color32,
    pub sobre_acento: Color32,
    /// Fondo suave del acento (fila seleccionada, resultado de búsqueda).
    pub suave: Color32,
    pub sobre_suave: Color32,
    /// Chip flotante sobre la selección.
    pub inverso: Color32,
    pub sobre_inverso: Color32,
    pub sombra: Color32,
    /// Mensajes de error y botón de cerrar la ventana.
    pub error: Color32,
    /// La página del PDF siempre es blanca, también en tema oscuro.
    pub pagina: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const CLARO: Paleta = Paleta {
    barras: hex(0xF3F2EF),
    paneles: hex(0xFFFFFF),
    hundido: hex(0xEBE9E5),
    lienzo: hex(0xE4E2DD),
    borde: hex(0xDDDAD4),
    borde_fuerte: hex(0xC9C5BD),
    texto: hex(0x1B1A18),
    texto2: hex(0x57534E),
    tenue: hex(0x6B6660),
    deshabilitado: hex(0xB3AEA6),
    acento: hex(0xC2410C),
    sobre_acento: hex(0xFFFFFF),
    suave: hex(0xFCE9DC),
    sobre_suave: hex(0x9A3412),
    inverso: hex(0x1B1A18),
    sobre_inverso: hex(0xFFFFFF),
    sombra: Color32::from_rgba_premultiplied(0, 0, 0, 30),
    error: hex(0xB91C1C),
    pagina: hex(0xFFFFFF),
};

pub const OSCURO: Paleta = Paleta {
    barras: hex(0x151517),
    paneles: hex(0x1C1C1F),
    hundido: hex(0x26262B),
    lienzo: hex(0x0E0E10),
    borde: hex(0x2C2C32),
    borde_fuerte: hex(0x3C3C44),
    texto: hex(0xEDEDEF),
    texto2: hex(0xB4B4BC),
    tenue: hex(0x8E8E98),
    deshabilitado: hex(0x55555D),
    acento: hex(0xFB923C),
    sobre_acento: hex(0x1B1208),
    suave: hex(0x3A2415),
    sobre_suave: hex(0xFDBA74),
    inverso: hex(0xEDEDEF),
    sobre_inverso: hex(0x151517),
    sombra: Color32::from_rgba_premultiplied(0, 0, 0, 115),
    error: hex(0xF87171),
    pagina: hex(0xFFFFFF),
};

impl Paleta {
    pub fn de(theme: Theme) -> &'static Paleta {
        match theme {
            Theme::Light => &CLARO,
            Theme::Dark => &OSCURO,
        }
    }

    /// Paleta del tema que egui está mostrando ahora (ya resuelve "Sistema").
    pub fn actual(ctx: &Context) -> &'static Paleta {
        Self::de(ctx.theme())
    }
}

/// Lo que el usuario elige en el selector de tema.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreferenciaTema {
    Claro,
    Oscuro,
    #[default]
    Sistema,
}

impl PreferenciaTema {
    pub fn a_egui(self) -> ThemePreference {
        match self {
            Self::Claro => ThemePreference::Light,
            Self::Oscuro => ThemePreference::Dark,
            Self::Sistema => ThemePreference::System,
        }
    }

    /// Texto corto para guardar en el almacenamiento de eframe.
    pub fn como_texto(self) -> &'static str {
        match self {
            Self::Claro => "claro",
            Self::Oscuro => "oscuro",
            Self::Sistema => "sistema",
        }
    }

    pub fn desde_texto(s: &str) -> Self {
        match s {
            "claro" => Self::Claro,
            "oscuro" => Self::Oscuro,
            _ => Self::Sistema,
        }
    }

    /// Para el atajo Ctrl + Mayús + T: alterna claro y oscuro.
    pub fn alternar(self, tema_visible: Theme) -> Self {
        match tema_visible {
            Theme::Light => Self::Oscuro,
            Theme::Dark => Self::Claro,
        }
    }
}

pub fn aplicar_preferencia(ctx: &Context, pref: PreferenciaTema) {
    ctx.set_theme(pref.a_egui());
}

/// Registra los dos temas y el espaciado. Llamar una vez.
/// Las fuentes las instala `fonts::register_egui_fonts`, que parte de [`definiciones_fuentes`].
pub fn instalar(ctx: &Context) {
    ctx.set_visuals_of(Theme::Light, visuals(&CLARO, false));
    ctx.set_visuals_of(Theme::Dark, visuals(&OSCURO, true));
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(6.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 7.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.window_margin = Margin::same(12);
        s.spacing.icon_width = 16.0;
    });
}

pub fn visuals(p: &Paleta, oscuro: bool) -> Visuals {
    let mut v = if oscuro { Visuals::dark() } else { Visuals::light() };
    let r = CornerRadius::same(8);

    v.override_text_color = Some(p.texto);
    v.weak_text_color = Some(p.tenue);
    v.hyperlink_color = p.acento;
    v.error_fg_color = p.error;

    v.panel_fill = p.paneles;
    v.window_fill = p.paneles;
    v.window_stroke = Stroke::new(1.0, p.borde);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = r;
    v.window_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: p.sombra };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 16, spread: 0, color: p.sombra };

    v.faint_bg_color = p.hundido;
    v.extreme_bg_color = p.hundido;
    v.text_edit_bg_color = Some(p.paneles);

    v.selection.bg_fill = p.suave;
    v.selection.stroke = Stroke::new(1.0, p.sobre_suave);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.paneles;
    w.noninteractive.weak_bg_fill = p.paneles;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.borde);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.texto2);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = p.hundido;
    w.inactive.weak_bg_fill = p.paneles;
    w.inactive.bg_stroke = Stroke::new(1.0, p.borde);
    w.inactive.fg_stroke = Stroke::new(1.0, p.texto);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = p.hundido;
    w.hovered.weak_bg_fill = p.hundido;
    w.hovered.bg_stroke = Stroke::new(1.0, p.borde_fuerte);
    w.hovered.fg_stroke = Stroke::new(1.5, p.texto);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.suave;
    w.active.weak_bg_fill = p.suave;
    w.active.bg_stroke = Stroke::new(1.0, p.acento);
    w.active.fg_stroke = Stroke::new(1.5, p.sobre_suave);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.hundido;
    w.open.weak_bg_fill = p.hundido;
    w.open.bg_stroke = Stroke::new(1.0, p.borde_fuerte);
    w.open.fg_stroke = Stroke::new(1.0, p.texto);
    w.open.corner_radius = r;

    v
}

/// Familias con nombre para pesos que egui no trae por defecto.
pub fn inter_medio() -> FontFamily {
    FontFamily::Name("Inter Medium".into())
}

pub fn inter_semibold() -> FontFamily {
    FontFamily::Name("Inter SemiBold".into())
}

/// Inter para la interfaz y JetBrains Mono para números (zoom, páginas, contadores).
/// Las rutas son relativas a este archivo: ajústalas si mueves `assets/`.
pub fn definiciones_fuentes() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let mut agregar = |nombre: &str, bytes: &'static [u8]| {
        f.font_data.insert(nombre.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    agregar("Inter", include_bytes!("../assets/fuentes/Inter-Regular.ttf"));
    agregar("Inter Medium", include_bytes!("../assets/fuentes/Inter-Medium.ttf"));
    agregar("Inter SemiBold", include_bytes!("../assets/fuentes/Inter-SemiBold.ttf"));
    agregar("JetBrains Mono", include_bytes!("../assets/fuentes/JetBrainsMono-Regular.ttf"));

    f.families.entry(FontFamily::Proportional).or_default().insert(0, "Inter".to_owned());
    f.families.entry(FontFamily::Monospace).or_default().insert(0, "JetBrains Mono".to_owned());
    // Los pesos con nombre caen en Inter Regular y luego en las fuentes de egui si falta un glifo.
    let respaldo = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (familia, fuente) in [(inter_medio(), "Inter Medium"), (inter_semibold(), "Inter SemiBold")] {
        let mut lista = vec![fuente.to_owned()];
        lista.extend(respaldo.iter().cloned());
        f.families.insert(familia, lista);
    }
    f
}

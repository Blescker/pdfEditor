use crate::fonts::measure_text_width;
use lopdf::ObjectId;
use std::sync::Arc;

/// Active interaction tool in the editor canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    /// Select overlays or click form fields to edit.
    Select,
    /// Select existing PDF text to copy to clipboard (Ctrl+C).
    CopyText,
    /// Hover and click existing PDF text lines to replace them in place.
    EditExistingText,
    /// Click or drag to create a new free text box.
    AddText,
    /// Drag to place an opaque cover (whiteout) rectangle.
    Whiteout,
}

/// How an overlay covers existing content underneath.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CoverMode {
    /// Cover only the tight bounding box of the original PDF text (never covers borders or adjacent columns).
    OriginalTextOnly([f32; 4]),
    /// Cover the entire overlay box.
    FullBox,
    /// Transparent background (only draws new text on top).
    None,
}

/// The 12 readable PDF Standard Type1 fonts (always supported by every PDF viewer without embedding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandardPdfFont {
    Helvetica,
    HelveticaBold,
    HelveticaOblique,
    HelveticaBoldOblique,
    TimesRoman,
    TimesBold,
    TimesItalic,
    TimesBoldItalic,
    Courier,
    CourierBold,
    CourierOblique,
    CourierBoldOblique,
}

impl StandardPdfFont {
    pub const ALL: [Self; 12] = [
        Self::Helvetica,
        Self::HelveticaBold,
        Self::HelveticaOblique,
        Self::HelveticaBoldOblique,
        Self::TimesRoman,
        Self::TimesBold,
        Self::TimesItalic,
        Self::TimesBoldItalic,
        Self::Courier,
        Self::CourierBold,
        Self::CourierOblique,
        Self::CourierBoldOblique,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Helvetica => "Helvetica (Estándar PDF)",
            Self::HelveticaBold => "Helvetica Negrita (PDF)",
            Self::HelveticaOblique => "Helvetica Cursiva (PDF)",
            Self::HelveticaBoldOblique => "Helvetica Negrita Cursiva (PDF)",
            Self::TimesRoman => "Times Roman (Estándar PDF)",
            Self::TimesBold => "Times Negrita (PDF)",
            Self::TimesItalic => "Times Cursiva (PDF)",
            Self::TimesBoldItalic => "Times Negrita Cursiva (PDF)",
            Self::Courier => "Courier (Estándar PDF)",
            Self::CourierBold => "Courier Negrita (PDF)",
            Self::CourierOblique => "Courier Cursiva (PDF)",
            Self::CourierBoldOblique => "Courier Negrita Cursiva (PDF)",
        }
    }

    pub fn pdf_base_font(self) -> &'static [u8] {
        match self {
            Self::Helvetica => b"Helvetica",
            Self::HelveticaBold => b"Helvetica-Bold",
            Self::HelveticaOblique => b"Helvetica-Oblique",
            Self::HelveticaBoldOblique => b"Helvetica-BoldOblique",
            Self::TimesRoman => b"Times-Roman",
            Self::TimesBold => b"Times-Bold",
            Self::TimesItalic => b"Times-Italic",
            Self::TimesBoldItalic => b"Times-BoldItalic",
            Self::Courier => b"Courier",
            Self::CourierBold => b"Courier-Bold",
            Self::CourierOblique => b"Courier-Oblique",
            Self::CourierBoldOblique => b"Courier-BoldOblique",
        }
    }

    pub fn pdf_resource_name(self) -> &'static [u8] {
        match self {
            Self::Helvetica => b"F_ED_H",
            Self::HelveticaBold => b"F_ED_HB",
            Self::HelveticaOblique => b"F_ED_HO",
            Self::HelveticaBoldOblique => b"F_ED_HBO",
            Self::TimesRoman => b"F_ED_T",
            Self::TimesBold => b"F_ED_TB",
            Self::TimesItalic => b"F_ED_TI",
            Self::TimesBoldItalic => b"F_ED_TBI",
            Self::Courier => b"F_ED_C",
            Self::CourierBold => b"F_ED_CB",
            Self::CourierOblique => b"F_ED_CO",
            Self::CourierBoldOblique => b"F_ED_CBO",
        }
    }

    pub fn is_monospace(self) -> bool {
        matches!(
            self,
            Self::Courier | Self::CourierBold | Self::CourierOblique | Self::CourierBoldOblique
        )
    }

    pub fn is_serif(self) -> bool {
        matches!(
            self,
            Self::TimesRoman | Self::TimesBold | Self::TimesItalic | Self::TimesBoldItalic
        )
    }

    pub fn is_bold(self) -> bool {
        matches!(
            self,
            Self::HelveticaBold
                | Self::HelveticaBoldOblique
                | Self::TimesBold
                | Self::TimesBoldItalic
                | Self::CourierBold
                | Self::CourierBoldOblique
        )
    }

    pub fn is_italic(self) -> bool {
        matches!(
            self,
            Self::HelveticaOblique
                | Self::HelveticaBoldOblique
                | Self::TimesItalic
                | Self::TimesBoldItalic
                | Self::CourierOblique
                | Self::CourierBoldOblique
        )
    }

    pub fn from_style(is_mono: bool, is_serif: bool, is_bold: bool, is_italic: bool) -> Self {
        match (is_mono, is_serif, is_bold, is_italic) {
            (true, _, true, true) => Self::CourierBoldOblique,
            (true, _, true, false) => Self::CourierBold,
            (true, _, false, true) => Self::CourierOblique,
            (true, _, false, false) => Self::Courier,
            (false, true, true, true) => Self::TimesBoldItalic,
            (false, true, true, false) => Self::TimesBold,
            (false, true, false, true) => Self::TimesItalic,
            (false, true, false, false) => Self::TimesRoman,
            (false, false, true, true) => Self::HelveticaBoldOblique,
            (false, false, true, false) => Self::HelveticaBold,
            (false, false, false, true) => Self::HelveticaOblique,
            (false, false, false, false) => Self::Helvetica,
        }
    }
}

/// Reference to an original PDF `/Font` object detected in the document.
#[derive(Debug, Clone, PartialEq)]
pub struct OriginalPdfFontRef {
    pub page_index: usize,
    pub font_obj_id: Option<(u32, u16)>,
    pub resource_name: Option<Vec<u8>>,
    pub base_font: String,
    pub subtype: String,
    pub is_subset: bool,
    pub is_bold: bool,
    pub is_italic: bool,
    pub is_serif: bool,
    pub is_monospace: bool,
    pub ascent_ratio: f32,
    pub embedded_sfnt: Option<Arc<Vec<u8>>>,
}

impl OriginalPdfFontRef {
    pub fn clean_name(&self) -> &str {
        strip_subset_prefix(&self.base_font)
    }
}

/// Font choice attached to an overlay or detected line.
#[derive(Debug, Clone, PartialEq)]
pub enum FontChoice {
    /// Keep/reuse the original font from the PDF itself (falling back to exact system/standard match only if needed).
    Original(OriginalPdfFontRef),
    /// One of the 12 PDF Standard Type1 fonts.
    Standard(StandardPdfFont),
    /// A system TrueType/OpenType font indexed from OS fonts (keyed by PostScript name).
    System {
        postscript_name: String,
        label: String,
        is_bold: bool,
        is_italic: bool,
        is_serif: bool,
        is_monospace: bool,
    },
}

impl FontChoice {
    pub fn display_label(&self) -> String {
        match self {
            Self::Original(orig) => {
                let name = orig.clean_name();
                if name.is_empty() {
                    "Original del PDF".to_string()
                } else {
                    format!("Original: {name}")
                }
            }
            Self::Standard(s) => s.label().to_string(),
            Self::System { label, .. } => label.clone(),
        }
    }

    pub fn is_monospace(&self) -> bool {
        match self {
            Self::Original(o) => o.is_monospace,
            Self::Standard(s) => s.is_monospace(),
            Self::System { is_monospace, .. } => *is_monospace,
        }
    }

    pub fn is_bold(&self) -> bool {
        match self {
            Self::Original(o) => o.is_bold,
            Self::Standard(s) => s.is_bold(),
            Self::System { is_bold, .. } => *is_bold,
        }
    }

    pub fn is_italic(&self) -> bool {
        match self {
            Self::Original(o) => o.is_italic,
            Self::Standard(s) => s.is_italic(),
            Self::System { is_italic, .. } => *is_italic,
        }
    }

    pub fn is_serif(&self) -> bool {
        match self {
            Self::Original(o) => o.is_serif,
            Self::Standard(s) => s.is_serif(),
            Self::System { is_serif, .. } => *is_serif,
        }
    }
}

pub fn strip_subset_prefix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() > 7 && bytes[6] == b'+' && bytes[..6].iter().all(|b| b.is_ascii_uppercase()) {
        &name[7..]
    } else {
        name
    }
}

/// Horizontal text alignment inside an overlay box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Izquierda",
            Self::Center => "Centro",
            Self::Right => "Derecha",
        }
    }
}

/// Kind of AcroForm field detected in the PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormFieldKind {
    Text,
    Checkbox { export_value: String },
    Choice { options: Vec<String> },
}

/// An interactive AcroForm widget extracted from the PDF.
#[derive(Debug, Clone)]
pub struct FormField {
    pub id: ObjectId,
    pub parent_id: Option<ObjectId>,
    pub name: String,
    pub kind: FormFieldKind,
    pub page_index: usize,
    /// Visual coordinates `[x, y, width, height]` with top-left origin in PDF points.
    pub visual_rect: [f32; 4],
    /// Raw PDF user-space `[x0, y0, x1, y1]`.
    pub pdf_rect: [f32; 4],
    pub value: String,
    pub original_value: String,
    pub font_size: f32,
    pub default_appearance: String,
    pub multiline: bool,
}

impl FormField {
    pub fn is_checked(&self) -> bool {
        self.value != "Off" && !self.value.is_empty()
    }

    pub fn toggle_checkbox(&mut self) {
        if let FormFieldKind::Checkbox { export_value } = &self.kind {
            if self.is_checked() {
                self.value = "Off".to_string();
            } else {
                self.value = export_value.clone();
            }
        }
    }
}

/// Kind of user-created overlay edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    TextBox,
    Whiteout,
}

/// A free text box, replacement text, or whiteout block placed on a PDF page.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayItem {
    pub id: u64,
    pub page_index: usize,
    pub kind: OverlayKind,
    /// Visual coordinates `[x, y, width, height]` with top-left origin in PDF points.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    pub font: FontChoice,
    pub font_size: f32,
    /// Horizontal scaling ratio (default 1.0) for non-uniform PDF text matrices.
    pub horiz_scale: f32,
    pub text_color: [u8; 3],
    pub text_alpha: f32,
    pub cover_mode: CoverMode,
    pub bg_color: [u8; 3],
    pub align: TextAlign,
    /// Whether this overlay was placed with exact PDF baseline alignment (0pt top padding).
    pub exact_baseline: bool,
}

/// Existing text line detected on a page via content stream interpretation.
#[derive(Debug, Clone)]
pub struct DetectedTextLine {
    /// Visual coordinates `[x, y, width, height]` with top-left origin in PDF points.
    pub visual_rect: [f32; 4],
    pub baseline_y: f32,
    pub text: String,
    pub estimated_font_size: f32,
    pub horiz_scale: f32,
    pub detected_font: FontChoice,
    pub detected_color: [u8; 3],
    pub detected_alpha: f32,
    pub detected_bg_color: [u8; 3],
}

/// Undo/Redo state snapshot for document edits.
#[derive(Debug, Clone)]
pub struct EditorSnapshot {
    pub overlays: Vec<OverlayItem>,
    pub form_values: Vec<String>,
}

/// Estimate line wrapping in visual points for both UI preview and PDF export.
pub fn wrap_text_lines(
    text: &str,
    max_width_pts: f32,
    font: &FontChoice,
    font_size: f32,
    horiz_scale: f32,
    exact_baseline: bool,
) -> Vec<String> {
    let pad = if exact_baseline { 0.5 } else { 4.0 };
    let usable_width = (max_width_pts - pad).max(font_size * 0.8);
    let mut result = Vec::new();

    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            result.push(String::new());
            continue;
        }

        let mut current = String::new();
        for word in paragraph.split_inclusive(' ') {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current}{word}")
            };

            if measure_text_width(&candidate, font, font_size) * horiz_scale <= usable_width
                || current.is_empty()
            {
                current = candidate;
            } else {
                result.push(current.trim_end().to_string());
                current = word.trim_start().to_string();
            }
        }

        if !current.is_empty() {
            result.push(current.trim_end().to_string());
        }
    }

    if result.is_empty() {
        result.push(String::new());
    }

    result
}

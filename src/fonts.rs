use crate::model::{FontChoice, OriginalPdfFontRef, StandardPdfFont, strip_subset_prefix};
use eframe::egui;
use skrifa::instance::{LocationRef, Size};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone)]
pub struct SystemFontEntry {
    pub path: PathBuf,
    pub ttc_index: u32,
    pub is_ttc: bool,
    pub postscript_name: String,
    pub family_name: String,
    pub subfamily_name: String,
    pub normalized_ps: String,
    pub normalized_full: String,
    pub weight: i32,
    pub is_italic: bool,
    pub is_condensed: bool,
    pub is_serif: bool,
    pub is_monospace: bool,
}

impl SystemFontEntry {
    pub fn display_label(&self) -> String {
        if self.subfamily_name.is_empty() || self.subfamily_name.eq_ignore_ascii_case("Regular") {
            self.family_name.clone()
        } else {
            format!("{} {}", self.family_name, self.subfamily_name)
        }
    }

    pub fn to_font_choice(&self) -> FontChoice {
        FontChoice::System {
            postscript_name: self.postscript_name.clone(),
            label: self.display_label(),
            is_bold: self.weight >= 600,
            is_italic: self.is_italic,
            is_serif: self.is_serif,
            is_monospace: self.is_monospace,
        }
    }
}

#[derive(Clone)]
pub struct LoadedSfntMetrics {
    pub bytes: Arc<Vec<u8>>,
    pub ttc_index: u32,
    pub is_ttc: bool,
    pub ascent: i32,
    pub descent: i32,
    pub cap_height: i32,
    pub italic_angle: f32,
    pub bbox: [i32; 4],
    pub is_monospace: bool,
    /// Widths in 1000-unit em space for WinAnsi byte codes `32..=255` (length 224).
    pub winansi_widths: Vec<i32>,
}

static SYSTEM_INDEX: OnceLock<Vec<SystemFontEntry>> = OnceLock::new();
static METRICS_CACHE: OnceLock<Mutex<HashMap<String, LoadedSfntMetrics>>> = OnceLock::new();
static REGISTERED_EGUI_FONTS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static EGUI_FONT_DEFS: OnceLock<Mutex<egui::FontDefinitions>> = OnceLock::new();

pub fn system_font_index() -> &'static [SystemFontEntry] {
    SYSTEM_INDEX.get_or_init(scan_system_fonts)
}

fn metrics_cache() -> &'static Mutex<HashMap<String, LoadedSfntMetrics>> {
    METRICS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn registered_egui_set() -> &'static Mutex<HashSet<String>> {
    REGISTERED_EGUI_FONTS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn egui_font_defs() -> &'static Mutex<egui::FontDefinitions> {
    EGUI_FONT_DEFS.get_or_init(|| Mutex::new(crate::tema::definiciones_fuentes()))
}

fn font_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(windir).join("Fonts"));
    } else {
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }
    dirs
}

fn scan_system_fonts() -> Vec<SystemFontEntry> {
    let mut entries = Vec::new();
    let mut seen_ps = HashSet::new();

    for dir in font_search_dirs() {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let is_ttc = ext.eq_ignore_ascii_case("ttc") || ext.eq_ignore_ascii_case("otc");
            let is_single = ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf");
            if !is_ttc && !is_single {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let max_idx = if is_ttc { 16 } else { 1 };
            for idx in 0..max_idx {
                let Ok(font_ref) = FontRef::from_index(&bytes, idx) else {
                    break;
                };
                let Some(parsed) = extract_entry_metadata(&font_ref, path.clone(), idx, is_ttc)
                else {
                    continue;
                };
                if seen_ps.insert(parsed.normalized_ps.clone()) {
                    entries.push(parsed);
                }
            }
        }
    }

    entries.sort_by(|a, b| a.display_label().cmp(&b.display_label()));
    entries
}

fn extract_entry_metadata(
    font_ref: &FontRef<'_>,
    path: PathBuf,
    ttc_index: u32,
    is_ttc: bool,
) -> Option<SystemFontEntry> {
    let family_name = read_name_string(font_ref, StringId::FAMILY_NAME).unwrap_or_default();
    if family_name.is_empty() {
        return None;
    }
    let subfamily_name = read_name_string(font_ref, StringId::SUBFAMILY_NAME).unwrap_or_default();
    let postscript_name = read_name_string(font_ref, StringId::POSTSCRIPT_NAME)
        .unwrap_or_else(|| format!("{}-{}", family_name, subfamily_name).replace(' ', ""));

    let attrs = font_ref.attributes();
    let metrics = font_ref.metrics(Size::new(1000.0), LocationRef::default());
    let ps_lower = postscript_name.to_ascii_lowercase();
    let sub_lower = subfamily_name.to_ascii_lowercase();
    let fam_lower = family_name.to_ascii_lowercase();

    let weight = attrs.weight.value().round() as i32;
    let is_italic = attrs.style != skrifa::attribute::Style::Normal
        || metrics.italic_angle.abs() > 0.5
        || sub_lower.contains("italic")
        || sub_lower.contains("oblique")
        || ps_lower.contains("italic")
        || ps_lower.contains("oblique");
    let is_condensed = attrs.stretch.ratio() < 0.9
        || fam_lower.contains("narrow")
        || fam_lower.contains("condensed")
        || ps_lower.contains("narrow")
        || ps_lower.contains("condensed");
    let is_monospace = metrics.is_monospace
        || fam_lower.contains("courier")
        || fam_lower.contains("consolas")
        || fam_lower.contains("mono");
    let is_serif = fam_lower.contains("times")
        || fam_lower.contains("georgia")
        || fam_lower.contains("cambria")
        || fam_lower.contains("garamond")
        || fam_lower.contains("palatino")
        || fam_lower.contains("serif");

    let normalized_ps = normalize_font_key(&postscript_name);
    let normalized_full = normalize_font_key(&format!("{family_name}{subfamily_name}"));

    Some(SystemFontEntry {
        path,
        ttc_index,
        is_ttc,
        postscript_name,
        family_name,
        subfamily_name,
        normalized_ps,
        normalized_full,
        weight,
        is_italic,
        is_condensed,
        is_serif,
        is_monospace,
    })
}

fn read_name_string(font_ref: &FontRef<'_>, id: StringId) -> Option<String> {
    let mut best: Option<String> = None;
    for s in font_ref.localized_strings(id) {
        let val = s.to_string();
        if val.is_empty() {
            continue;
        }
        if s.language().is_some_and(|l| l.starts_with("en")) {
            return Some(val);
        }
        if best.is_none() {
            best = Some(val);
        }
    }
    best
}

pub fn normalize_font_key(name: &str) -> String {
    strip_subset_prefix(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Curated + dynamic font choices shown in the UI font selector.
pub fn curated_ui_fonts() -> Vec<FontChoice> {
    let index = system_font_index();
    let mut out = Vec::new();
    let preferred_families = [
        "Arial",
        "Arial Narrow",
        "Calibri",
        "Cambria",
        "Consolas",
        "Courier New",
        "Georgia",
        "Segoe UI",
        "Tahoma",
        "Times New Roman",
        "Trebuchet MS",
        "Verdana",
        "Garamond",
    ];

    for entry in index {
        if preferred_families
            .iter()
            .any(|p| entry.family_name.eq_ignore_ascii_case(p))
        {
            out.push(entry.to_font_choice());
        }
    }

    for &std_font in StandardPdfFont::ALL.iter() {
        out.push(FontChoice::Standard(std_font));
    }

    out
}

/// Find a Windows system font matching a PDF `/BaseFont` name (e.g. `"Arial,Italic"`, `"ABCDEE+Calibri-Bold"`, `"Georgia-Italic"`).
pub fn find_matching_system_font(
    raw_base_font: &str,
    is_bold: bool,
    is_italic: bool,
) -> Option<&'static SystemFontEntry> {
    let index = system_font_index();
    if index.is_empty() {
        return None;
    }

    let clean = strip_subset_prefix(raw_base_font);
    let norm = normalize_font_key(clean);
    if norm.is_empty() {
        return None;
    }

    // 1. Exact PostScript or Family+Subfamily normalized match (e.g. "arialitalic" matches "Arial-ItalicMT" or "Arial,Italic").
    let norm_mt = format!("{norm}mt");
    let norm_psmt = format!("{norm}psmt");
    if let Some(exact) = index.iter().find(|e| {
        e.normalized_ps == norm
            || e.normalized_full == norm
            || e.normalized_ps == norm_mt
            || e.normalized_ps == norm_psmt
    }) {
        return Some(exact);
    }

    // Strip style suffixes and "mt"/"ps" iteratively so e.g. "timesnewromanpsbolditalicmt" -> "timesnewroman".
    let stripped_family = strip_style_tokens(&norm);
    let aliased_family = alias_family_key(&stripped_family);
    if aliased_family.is_empty() {
        return None;
    }
    let want_condensed = norm.contains("narrow") || norm.contains("condensed");

    // 2. Score matching family entries by weight/italic/condensed match.
    let mut best: Option<(i32, &SystemFontEntry)> = None;
    for entry in index {
        let fam_norm = normalize_font_key(&entry.family_name);
        if fam_norm != aliased_family
            && !(want_condensed
                && fam_norm.starts_with(&aliased_family)
                && entry.is_condensed)
        {
            continue;
        }
        let mut score = 100;
        if (entry.weight >= 600) == is_bold {
            score += 40;
        }
        if entry.is_italic == is_italic {
            score += 40;
        }
        if entry.is_condensed == want_condensed {
            score += 20;
        }
        if !entry.is_ttc {
            score += 5;
        }
        if best.is_none_or(|(bs, _)| score > bs) {
            best = Some((score, entry));
        }
    }

    best.map(|(_, e)| e)
}

fn strip_style_tokens(norm: &str) -> String {
    let mut s = norm.to_string();
    loop {
        let before = s.clone();
        for suffix in [
            "bolditalic",
            "boldoblique",
            "semibolditalic",
            "demibolditalic",
            "italic",
            "oblique",
            "slant",
            "regular",
            "normal",
            "roman",
            "bold",
            "semibold",
            "demibold",
            "demi",
            "black",
            "heavy",
            "medium",
            "light",
            "psmt",
            "mt",
            "ps",
            "std",
            "pro",
        ] {
            if let Some(stripped) = s.strip_suffix(suffix)
                && stripped.len() >= 3
            {
                s = stripped.to_string();
                break;
            }
        }
        if s == before {
            break;
        }
    }
    s
}

fn alias_family_key(stripped: &str) -> String {
    match stripped {
        "liberationsans" | "arimo" | "nimbussanl" | "nimbussans" | "helveticaneue" => {
            "arial".to_string()
        }
        "liberationserif" | "tinos" | "nimbusromno9l" | "nimbusroman" => {
            "timesnewroman".to_string()
        }
        "liberationmono" | "cousine" | "nimbusmono" | "courier" => "couriernew".to_string(),
        "carlito" => "calibri".to_string(),
        "caladea" => "cambria".to_string(),
        other => other.to_string(),
    }
}

/// Match a PDF standard Type1 font name cleanly (keeping Helvetica as Helvetica, Times as Times, Courier as Courier).
pub fn match_standard_pdf_font(
    raw_base_font: &str,
    is_bold: bool,
    is_italic: bool,
    is_serif: bool,
    is_monospace: bool,
) -> Option<StandardPdfFont> {
    let clean = strip_subset_prefix(raw_base_font).to_ascii_lowercase();
    if clean.contains("helvetica") {
        return Some(StandardPdfFont::from_style(false, false, is_bold, is_italic));
    }
    if clean == "times"
        || clean.starts_with("times-")
        || clean.starts_with("timesroman")
        || clean.contains("times-roman")
    {
        return Some(StandardPdfFont::from_style(false, true, is_bold, is_italic));
    }
    if clean == "courier" || clean.starts_with("courier-") {
        return Some(StandardPdfFont::from_style(true, false, is_bold, is_italic));
    }
    if is_monospace || is_serif {
        return Some(StandardPdfFont::from_style(
            is_monospace,
            is_serif,
            is_bold,
            is_italic,
        ));
    }
    None
}

/// Load & cache SFNT metrics (either from a Windows system font or embedded PDF bytes).
pub fn load_metrics_for_postscript(ps_name: &str) -> Option<LoadedSfntMetrics> {
    let key = normalize_font_key(ps_name);
    if let Some(cached) = metrics_cache().lock().unwrap().get(&key).cloned() {
        return Some(cached);
    }

    let entry = system_font_index()
        .iter()
        .find(|e| e.normalized_ps == key || e.normalized_full == key)
        .or_else(|| find_matching_system_font(ps_name, false, false))?;

    let bytes = std::fs::read(&entry.path).ok()?;
    let loaded = parse_sfnt_metrics(bytes, entry.ttc_index, entry.is_ttc)?;
    metrics_cache()
        .lock()
        .unwrap()
        .insert(key, loaded.clone());
    Some(loaded)
}

pub fn parse_sfnt_metrics(
    bytes: Vec<u8>,
    ttc_index: u32,
    is_ttc: bool,
) -> Option<LoadedSfntMetrics> {
    let font_ref = FontRef::from_index(&bytes, ttc_index).ok()?;
    let metrics = font_ref.metrics(Size::new(1000.0), LocationRef::default());
    let glyph_metrics = font_ref.glyph_metrics(Size::new(1000.0), LocationRef::default());
    let charmap = font_ref.charmap();

    let mut winansi_widths = Vec::with_capacity(224);
    for byte in 32u8..=255u8 {
        let ch = winansi_byte_to_char(byte);
        let width = ch
            .and_then(|c| charmap.map(c))
            .and_then(|gid| glyph_metrics.advance_width(gid))
            .unwrap_or(500.0);
        winansi_widths.push(width.round() as i32);
    }

    let bbox = metrics
        .bounds
        .map(|b| {
            [
                b.x_min.round() as i32,
                b.y_min.round() as i32,
                b.x_max.round() as i32,
                b.y_max.round() as i32,
            ]
        })
        .unwrap_or([-200, -250, 1100, 950]);

    let ascent = metrics.ascent.round() as i32;
    let descent = metrics.descent.round() as i32;
    let cap_height = metrics
        .cap_height
        .map(|v| v.round() as i32)
        .unwrap_or((ascent as f32 * 0.72).round() as i32);

    Some(LoadedSfntMetrics {
        bytes: Arc::new(bytes),
        ttc_index,
        is_ttc,
        ascent,
        descent,
        cap_height,
        italic_angle: metrics.italic_angle,
        bbox,
        is_monospace: metrics.is_monospace,
        winansi_widths,
    })
}

/// Register the common Windows fonts into `egui` at startup.
pub fn register_egui_fonts(ctx: &egui::Context) {
    let mut defs = egui_font_defs().lock().unwrap();
    let mut reg_set = registered_egui_set().lock().unwrap();
    let common = [
        "Arial",
        "Arial Narrow",
        "Calibri",
        "Cambria",
        "Consolas",
        "Courier New",
        "Georgia",
        "Segoe UI",
        "Tahoma",
        "Times New Roman",
        "Trebuchet MS",
        "Verdana",
    ];

    for entry in system_font_index() {
        if entry.is_ttc {
            continue;
        }
        if !common
            .iter()
            .any(|c| entry.family_name.eq_ignore_ascii_case(c))
        {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&entry.path) {
            let key = entry.normalized_ps.clone();
            defs.font_data
                .insert(key.clone(), Arc::new(egui::FontData::from_owned(bytes)));
            defs.families
                .insert(egui::FontFamily::Name(Arc::from(key.as_str())), vec![key.clone()]);
            reg_set.insert(key);
        }
    }

    ctx.set_fonts(defs.clone());
}

/// Ensure a specific `FontChoice` (embedded PDF font or any Windows system font) is registered in `egui`
/// so the live canvas preview displays the exact font instead of egui's default UI font.
pub fn ensure_egui_font_registered(ctx: &egui::Context, font: &FontChoice) {
    let key_and_bytes: Option<(String, Vec<u8>)> = match font {
        FontChoice::Original(orig) => {
            if let Some(sys) =
                find_matching_system_font(&orig.base_font, orig.is_bold, orig.is_italic)
            {
                let key = sys.normalized_ps.clone();
                if registered_egui_set().lock().unwrap().contains(&key) {
                    return;
                }
                std::fs::read(&sys.path).ok().map(|b| (key, b))
            } else if !orig.is_subset
                && let Some(sfnt) = &orig.embedded_sfnt
            {
                let key = format!("pdf_{}", normalize_font_key(&orig.base_font));
                if registered_egui_set().lock().unwrap().contains(&key) {
                    return;
                }
                Some((key, sfnt.as_ref().clone()))
            } else {
                None
            }
        }
        FontChoice::System {
            postscript_name, ..
        } => {
            let key = normalize_font_key(postscript_name);
            if registered_egui_set().lock().unwrap().contains(&key) {
                return;
            }
            load_metrics_for_postscript(postscript_name).map(|m| (key, m.bytes.as_ref().clone()))
        }
        FontChoice::Standard(_) => None,
    };

    if let Some((key, bytes)) = key_and_bytes {
        let mut defs = egui_font_defs().lock().unwrap();
        let mut reg_set = registered_egui_set().lock().unwrap();
        if reg_set.insert(key.clone()) {
            defs.font_data
                .insert(key.clone(), Arc::new(egui::FontData::from_owned(bytes)));
            defs.families.insert(
                egui::FontFamily::Name(Arc::from(key.as_str())),
                vec![key],
            );
            ctx.set_fonts(defs.clone());
        }
    }
}

/// Resolve the `egui::FontFamily` key for a `FontChoice` (using registered TTF if present).
pub fn egui_font_id(font: &FontChoice, size: f32) -> egui::FontId {
    let ps_key = match font {
        FontChoice::Original(orig) => {
            if let Some(sys) =
                find_matching_system_font(&orig.base_font, orig.is_bold, orig.is_italic)
            {
                Some(sys.normalized_ps.clone())
            } else if !orig.is_subset && orig.embedded_sfnt.is_some() {
                Some(format!("pdf_{}", normalize_font_key(&orig.base_font)))
            } else {
                // Mirror standard PDF fonts or bold/italic fallback visually in egui using Arial/Times/Courier TTFs!
                let std_f = match_standard_pdf_font(
                    orig.clean_name(),
                    orig.is_bold,
                    orig.is_italic,
                    orig.is_serif,
                    orig.is_monospace,
                )
                .unwrap_or_else(|| {
                    StandardPdfFont::from_style(
                        orig.is_monospace,
                        orig.is_serif,
                        orig.is_bold,
                        orig.is_italic,
                    )
                });
                Some(normalize_font_key(standard_mirror_ps(std_f)))
            }
        }
        FontChoice::System {
            postscript_name, ..
        } => Some(normalize_font_key(postscript_name)),
        FontChoice::Standard(std_f) => Some(normalize_font_key(standard_mirror_ps(*std_f))),
    };

    if let Some(key) = ps_key
        && registered_egui_set().lock().unwrap().contains(&key)
    {
        return egui::FontId::new(size.max(4.0), egui::FontFamily::Name(Arc::from(key)));
    }

    let fallback = if font.is_monospace() {
        egui::FontFamily::Monospace
    } else {
        egui::FontFamily::Proportional
    };
    egui::FontId::new(size.max(4.0), fallback)
}

fn standard_mirror_ps(std_f: StandardPdfFont) -> &'static str {
    match std_f {
        StandardPdfFont::Helvetica => "ArialMT",
        StandardPdfFont::HelveticaBold => "Arial-BoldMT",
        StandardPdfFont::HelveticaOblique => "Arial-ItalicMT",
        StandardPdfFont::HelveticaBoldOblique => "Arial-BoldItalicMT",
        StandardPdfFont::TimesRoman => "TimesNewRomanPSMT",
        StandardPdfFont::TimesBold => "TimesNewRomanPS-BoldMT",
        StandardPdfFont::TimesItalic => "TimesNewRomanPS-ItalicMT",
        StandardPdfFont::TimesBoldItalic => "TimesNewRomanPS-BoldItalicMT",
        StandardPdfFont::Courier => "CourierNewPSMT",
        StandardPdfFont::CourierBold => "CourierNewPS-BoldMT",
        StandardPdfFont::CourierOblique => "CourierNewPS-ItalicMT",
        StandardPdfFont::CourierBoldOblique => "CourierNewPS-BoldItalicMT",
    }
}

/// Measure text width in PDF points using real SFNT metrics when available.
pub fn measure_text_width(text: &str, font: &FontChoice, font_size: f32) -> f32 {
    let loaded = match font {
        FontChoice::System {
            postscript_name, ..
        } => load_metrics_for_postscript(postscript_name),
        FontChoice::Original(orig) => {
            if let Some(sfnt) = &orig.embedded_sfnt {
                if let Some(w) = measure_with_raw_sfnt(sfnt, text, font_size) {
                    return w;
                }
            }
            find_matching_system_font(&orig.base_font, orig.is_bold, orig.is_italic)
                .and_then(|e| load_metrics_for_postscript(&e.postscript_name))
        }
        FontChoice::Standard(_) => None,
    };

    if let Some(loaded) = loaded {
        let total_units: i32 = text
            .chars()
            .map(|ch| {
                let b = char_to_winansi_byte(ch).unwrap_or(b' ');
                if b >= 32 {
                    loaded.winansi_widths[(b - 32) as usize]
                } else {
                    0
                }
            })
            .sum();
        return (total_units as f32 / 1000.0) * font_size;
    }

    if font.is_monospace() {
        return text.chars().count() as f32 * font_size * 0.60;
    }

    let bold_factor = if font.is_bold() { 1.05 } else { 1.0 };
    let units: f32 = text
        .chars()
        .map(|ch| match ch {
            'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '\'' | '|' => 0.28,
            'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' => 0.34,
            ' ' => 0.28,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.82,
            'A'..='Z' | 'Á' | 'É' | 'Í' | 'Ó' | 'Ú' | 'Ñ' | 'Ü' => 0.66,
            '0'..='9' => 0.56,
            _ => 0.52,
        })
        .sum();

    units * font_size * bold_factor
}

fn measure_with_raw_sfnt(bytes: &[u8], text: &str, font_size: f32) -> Option<f32> {
    let font_ref = FontRef::from_index(bytes, 0).ok()?;
    let glyph_metrics = font_ref.glyph_metrics(Size::new(1000.0), LocationRef::default());
    let charmap = font_ref.charmap();
    let mut sum = 0.0f32;
    for ch in text.chars() {
        let gid = charmap.map(ch)?;
        if gid.to_u32() == 0 {
            return None;
        }
        sum += glyph_metrics.advance_width(gid).unwrap_or(500.0);
    }
    Some((sum / 1000.0) * font_size)
}

pub fn font_choice_ascent_ratio(font: &FontChoice) -> f32 {
    match font {
        FontChoice::Original(orig) => orig.ascent_ratio,
        FontChoice::System {
            postscript_name, ..
        } => {
            if let Some(m) = load_metrics_for_postscript(postscript_name) {
                let r = m.ascent as f32 / 1000.0;
                if (0.4..1.3).contains(&r) {
                    return r;
                }
            }
            0.88
        }
        FontChoice::Standard(_) => 0.88,
    }
}

/// Convert `OriginalPdfFontRef` into the best matching `FontChoice` when creating a new fallback font.
pub fn resolve_fallback_font_choice(orig: &OriginalPdfFontRef) -> FontChoice {
    let clean = orig.clean_name();
    // Preserve Standard PDF Type1 families directly!
    if let Some(std_f) = match_standard_pdf_font(
        clean,
        orig.is_bold,
        orig.is_italic,
        false,
        false,
    ) {
        return FontChoice::Standard(std_f);
    }
    if let Some(sys) = find_matching_system_font(clean, orig.is_bold, orig.is_italic) {
        return sys.to_font_choice();
    }
    FontChoice::Standard(StandardPdfFont::from_style(
        orig.is_monospace,
        orig.is_serif,
        orig.is_bold,
        orig.is_italic,
    ))
}

pub fn char_to_winansi_byte(ch: char) -> Option<u8> {
    let bytes = lopdf::Document::encode_text(
        &lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"),
        &ch.to_string(),
    );
    if bytes.len() == 1 {
        Some(bytes[0])
    } else {
        None
    }
}

fn winansi_byte_to_char(byte: u8) -> Option<char> {
    let s = lopdf::Document::decode_text(
        &lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"),
        &[byte],
    )
    .ok()?;
    s.chars().next()
}

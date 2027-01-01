use crate::fonts::{
    font_choice_ascent_ratio, load_metrics_for_postscript, match_standard_pdf_font,
    find_matching_system_font,
};
use crate::model::{
    DetectedTextLine, FontChoice, OriginalPdfFontRef, StandardPdfFont, strip_subset_prefix,
};
use anyhow::{Context as _, Result, anyhow};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, SoftMask, interpret_page,
};
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::content::TypedIter;
use hayro::hayro_syntax::content::ops::TypedInstruction;
use hayro::hayro_syntax::object::dict::keys::*;
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, Rect as PdfRect};
use hayro::hayro_syntax::page::{Page, Resources};
use hayro::kurbo::{Affine, BezPath, Point, Rect, Shape};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

/// Rendered RGBA8 bitmap for a single PDF page.
pub struct RenderedPage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Pure-Rust PDF renderer and text-layout extractor powered by `hayro`.
pub struct PdfRenderer {
    pdf: Pdf,
    interpreter_settings: InterpreterSettings,
}

impl PdfRenderer {
    /// Load PDF bytes into `hayro`.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        let pdf = Pdf::new(bytes).map_err(|err| anyhow!("No se pudo abrir el PDF: {err:?}"))?;
        Ok(Self {
            pdf,
            interpreter_settings: InterpreterSettings::default(),
        })
    }

    /// Total number of pages in the document.
    pub fn page_count(&self) -> usize {
        self.pdf.pages().len()
    }

    /// Visual `(width, height)` in PDF points (72 DPI) taking CropBox and rotation into account.
    pub fn page_dimensions(&self, page_index: usize) -> Option<(f32, f32)> {
        self.pdf
            .pages()
            .get(page_index)
            .map(|p| p.render_dimensions())
    }

    /// Affine transform mapping PDF user-space coordinates into visual top-left coordinates.
    pub fn pdf_to_visual_transform(&self, page_index: usize) -> Option<Affine> {
        self.pdf
            .pages()
            .get(page_index)
            .map(|p| p.initial_transform(true).to_kurbo())
    }

    /// Render a single page to unpremultiplied RGBA8 pixels at the given scale factor.
    pub fn render_page(&self, page_index: usize, scale: f32) -> Result<RenderedPage> {
        let page = self
            .pdf
            .pages()
            .get(page_index)
            .with_context(|| format!("Página {} fuera de rango", page_index + 1))?;

        let (base_w, base_h) = page.render_dimensions();
        let max_dim = base_w.max(base_h).max(1.0);
        let safe_scale = scale.clamp(0.2, 4096.0 / max_dim);

        let cache = RenderCache::new();
        let render_settings = RenderSettings::default();
        let pixmap_settings = PixmapSettings {
            x_scale: safe_scale,
            y_scale: safe_scale,
            bg_color: WHITE,
        };

        let pixmap = render(
            page,
            &cache,
            &self.interpreter_settings,
            &render_settings,
            &pixmap_settings,
        );

        let width = usize::from(pixmap.width());
        let height = usize::from(pixmap.height());
        let rgba = pixmap.take_rgba8(ImageAlphaType::Alpha);

        Ok(RenderedPage {
            width,
            height,
            rgba,
        })
    }

    /// Extract visual text lines, tight bounding boxes, exact baseline, exact original font ref, and color.
    pub fn extract_text_lines(&self, page_index: usize) -> Vec<DetectedTextLine> {
        let Some(page) = self.pdf.pages().get(page_index) else {
            return Vec::new();
        };

        let (width, height) = page.render_dimensions();
        let transform = page.initial_transform(true).to_kurbo();
        let target = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));

        let font_events = collect_page_font_events(page, page_index, transform);

        let interpreter_cache = InterpreterCache::new();
        let mut ctx = Context::new(
            transform,
            target,
            &interpreter_cache,
            page.xref(),
            self.interpreter_settings.clone(),
        );

        let mut device = TextExtractDevice::new(page_index, font_events);
        interpret_page(page, &mut ctx, &mut device);
        let mut lines = device.into_lines();

        for line in lines.iter_mut() {
            if line.detected_alpha < 0.0 {
                line.detected_alpha = 1.0;
            }
        }
        if let Ok(rendered) = self.render_page(page_index, 1.0) {
            refine_line_colors_from_pixmap(&mut lines, &rendered);
        }
        lines
    }
}

fn refine_line_colors_from_pixmap(lines: &mut [DetectedTextLine], rendered: &RenderedPage) {
    let w = rendered.width as i32;
    let h = rendered.height as i32;
    if w <= 0 || h <= 0 || rendered.rgba.len() < (w * h * 4) as usize {
        return;
    }

    let sample_px = |px: i32, py: i32| -> [u8; 3] {
        let cx = px.clamp(0, w - 1) as usize;
        let cy = py.clamp(0, h - 1) as usize;
        let idx = (cy * rendered.width + cx) * 4;
        [
            rendered.rgba[idx],
            rendered.rgba[idx + 1],
            rendered.rgba[idx + 2],
        ]
    };

    for line in lines.iter_mut() {
        let [x, y, rw, rh] = line.visual_rect;
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let x1 = (x + rw).ceil() as i32;
        let y1 = (y + rh).ceil() as i32;
        let ym = (y0 + y1) / 2;

        // Sample points at mid-height (to avoid top/bottom table borders) plus vertical offsets.
        // In a white table cell, at least one point (inside gaps or to the right/left) is pure white [255,255,255].
        let candidates = [
            sample_px(x1 + 3, ym),
            sample_px(x1 + 6, ym),
            sample_px(x0 - 3, ym),
            sample_px((x0 + x1) / 2, ym),
            sample_px(x0 + 2, y0),
            sample_px(x1 - 2, y0),
            sample_px(x0 + 2, y1),
            sample_px(x1 - 2, y1),
        ];

        let brightest = candidates
            .into_iter()
            .max_by_key(|&[r, g, b]| u16::from(r) + u16::from(g) + u16::from(b))
            .unwrap_or([255, 255, 255]);

        if brightest[0] >= 245 && brightest[1] >= 245 && brightest[2] >= 245 {
            line.detected_bg_color = [255, 255, 255];
        } else {
            // Only adopt a shaded cell background if multiple side samples agree uniformly (never from an antialiased border).
            let side_samples = [
                sample_px(x1 + 4, ym),
                sample_px(x1 + 7, ym),
                sample_px(x1 + 10, ym),
            ];
            let s0 = side_samples[0];
            let uniform_shaded = s0[0] > 175
                && s0[1] > 175
                && s0[2] > 175
                && side_samples.iter().all(|s| {
                    (i32::from(s[0]) - i32::from(s0[0])).abs() <= 4
                        && (i32::from(s[1]) - i32::from(s0[1])).abs() <= 4
                        && (i32::from(s[2]) - i32::from(s0[2])).abs() <= 4
                });
            line.detected_bg_color = if uniform_shaded { s0 } else { [255, 255, 255] };
        }
        let bg = line.detected_bg_color;

        // If the PDF painted using a Pattern/SoftMask (or if detected color looks uncomposited),
        // also check the strongest foreground pixel inside the text bbox when needed.
        if line.detected_alpha < 0.0 || (line.detected_color == [0, 0, 0] && line.detected_alpha < 0.99) {
            let mut best_dist = 0i32;
            let mut best_rgb = line.detected_color;
            for py in y0.max(0)..=y1.min(h - 1) {
                for px in x0.max(0)..=x1.min(w - 1) {
                    let rgb = sample_px(px, py);
                    let dist = (i32::from(rgb[0]) - i32::from(bg[0])).abs()
                        + (i32::from(rgb[1]) - i32::from(bg[1])).abs()
                        + (i32::from(rgb[2]) - i32::from(bg[2])).abs();
                    if dist > best_dist {
                        best_dist = dist;
                        best_rgb = rgb;
                    }
                }
            }
            if best_dist > 30 {
                line.detected_color = best_rgb;
                line.detected_alpha = 1.0;
            }
        }
    }
}

#[derive(Debug, Clone)]
struct PdfFontMeta {
    font_obj_id: Option<(u32, u16)>,
    resource_name: Option<Vec<u8>>,
    base_font: String,
    subtype: String,
    is_subset: bool,
    is_bold: bool,
    is_italic: bool,
    is_serif: bool,
    is_monospace: bool,
    ascent_ratio: f32,
}

#[derive(Debug, Clone)]
struct FontRunEvent {
    visual_pos: Point,
    meta: PdfFontMeta,
}

fn collect_page_font_events(
    page: &Page<'_>,
    page_index: usize,
    initial_transform: Affine,
) -> Vec<FontRunEvent> {
    let mut events = Vec::new();
    let mut state = StreamTrackState::new(initial_transform);
    let mut ops = page.typed_operations();
    walk_stream_ops(
        &mut ops,
        page.resources(),
        page_index,
        true,
        &mut state,
        &mut events,
        0,
    );
    events
}

#[derive(Clone)]
struct StreamTrackState {
    ctm: Affine,
    tm: Affine,
    tlm: Affine,
    leading: f64,
    font_size: f64,
    horiz_scale: f64,
    current_font: Option<PdfFontMeta>,
    stack: Vec<(Affine, Option<PdfFontMeta>, f64, f64, f64)>,
}

impl StreamTrackState {
    fn new(initial_ctm: Affine) -> Self {
        Self {
            ctm: initial_ctm,
            tm: Affine::IDENTITY,
            tlm: Affine::IDENTITY,
            leading: 0.0,
            font_size: 12.0,
            horiz_scale: 1.0,
            current_font: None,
            stack: Vec::new(),
        }
    }

    fn save(&mut self) {
        self.stack.push((
            self.ctm,
            self.current_font.clone(),
            self.leading,
            self.font_size,
            self.horiz_scale,
        ));
    }

    fn restore(&mut self) {
        if let Some((ctm, font, leading, font_size, horiz_scale)) = self.stack.pop() {
            self.ctm = ctm;
            self.current_font = font;
            self.leading = leading;
            self.font_size = font_size;
            self.horiz_scale = horiz_scale;
        }
    }
}

fn walk_stream_ops<'b, 'a>(
    ops: &mut TypedIter<'b>,
    resources: &Resources<'a>,
    page_index: usize,
    is_page_level: bool,
    state: &mut StreamTrackState,
    events: &mut Vec<FontRunEvent>,
    depth: usize,
) {
    if depth > 12 {
        return;
    }
    while let Some(op) = ops.next() {
        match op {
            TypedInstruction::SaveState(_) => state.save(),
            TypedInstruction::RestoreState(_) => state.restore(),
            TypedInstruction::Transform(t) => {
                let m = Affine::new([
                    t.0.as_f64(),
                    t.1.as_f64(),
                    t.2.as_f64(),
                    t.3.as_f64(),
                    t.4.as_f64(),
                    t.5.as_f64(),
                ]);
                state.ctm = state.ctm * m;
            }
            TypedInstruction::SetGraphicsState(gs) => {
                if let Some(ext) = resources.get_ext_g_state(gs.0)
                    && let Some(font_arr) = ext.get::<Array<'_>>(FONT)
                    && let Some(font_dict) = font_arr.iter::<Dict<'_>>().next()
                {
                    state.current_font = Some(parse_pdf_font_meta(
                        &font_dict,
                        None,
                    ));
                }
            }
            TypedInstruction::TextFont(tf) => {
                state.font_size = tf.1.as_f64();
                if let Some(font_dict) = resources.get_font(tf.0) {
                    let res_name = if is_page_level {
                        Some(tf.0.as_ref().to_vec())
                    } else {
                        None
                    };
                    state.current_font = Some(parse_pdf_font_meta(
                        &font_dict,
                        res_name,
                    ));
                }
            }
            TypedInstruction::HorizontalScaling(h) => {
                state.horiz_scale = h.0.as_f64() / 100.0;
            }
            TypedInstruction::TextLeading(tl) => {
                state.leading = tl.0.as_f64();
            }
            TypedInstruction::BeginText(_) => {
                state.tm = Affine::IDENTITY;
                state.tlm = Affine::IDENTITY;
            }
            TypedInstruction::SetTextMatrix(m) => {
                let tm = Affine::new([
                    m.0.as_f64(),
                    m.1.as_f64(),
                    m.2.as_f64(),
                    m.3.as_f64(),
                    m.4.as_f64(),
                    m.5.as_f64(),
                ]);
                state.tm = tm;
                state.tlm = tm;
            }
            TypedInstruction::NextLine(n) => {
                let next = state.tlm * Affine::translate((n.0.as_f64(), n.1.as_f64()));
                state.tlm = next;
                state.tm = next;
            }
            TypedInstruction::NextLineAndSetLeading(n) => {
                state.leading = -n.1.as_f64();
                let next = state.tlm * Affine::translate((n.0.as_f64(), n.1.as_f64()));
                state.tlm = next;
                state.tm = next;
            }
            TypedInstruction::NextLineUsingLeading(_) => {
                let next = state.tlm * Affine::translate((0.0, -state.leading));
                state.tlm = next;
                state.tm = next;
            }
            TypedInstruction::ShowText(s) => {
                let len = s.0.as_bytes().len();
                if len > 0
                    && let Some(meta) = &state.current_font
                {
                    let pos = (state.ctm * state.tm).translation();
                    events.push(FontRunEvent {
                        visual_pos: Point::new(pos.x, pos.y),
                        meta: meta.clone(),
                    });
                    let adv = (len as f64) * 0.52 * state.font_size * state.horiz_scale;
                    state.tm = state.tm * Affine::translate((adv, 0.0));
                }
            }
            TypedInstruction::NextLineAndShowText(s) => {
                let next = state.tlm * Affine::translate((0.0, -state.leading));
                state.tlm = next;
                state.tm = next;
                let len = s.0.as_bytes().len();
                if len > 0
                    && let Some(meta) = &state.current_font
                {
                    let pos = (state.ctm * state.tm).translation();
                    events.push(FontRunEvent {
                        visual_pos: Point::new(pos.x, pos.y),
                        meta: meta.clone(),
                    });
                    let adv = (len as f64) * 0.52 * state.font_size * state.horiz_scale;
                    state.tm = state.tm * Affine::translate((adv, 0.0));
                }
            }
            TypedInstruction::ShowTextWithParameters(p) => {
                let next = state.tlm * Affine::translate((0.0, -state.leading));
                state.tlm = next;
                state.tm = next;
                let len = p.2.as_bytes().len();
                if len > 0
                    && let Some(meta) = &state.current_font
                {
                    let pos = (state.ctm * state.tm).translation();
                    events.push(FontRunEvent {
                        visual_pos: Point::new(pos.x, pos.y),
                        meta: meta.clone(),
                    });
                    let adv = (len as f64) * 0.52 * state.font_size * state.horiz_scale;
                    state.tm = state.tm * Affine::translate((adv, 0.0));
                }
            }
            TypedInstruction::ShowTexts(arr) => {
                let mut recorded = false;
                for obj in arr.0.iter::<Object<'_>>() {
                    match obj {
                        Object::Number(num) => {
                            let dx = -(num.as_f64() / 1000.0) * state.font_size * state.horiz_scale;
                            state.tm = state.tm * Affine::translate((dx, 0.0));
                        }
                        Object::String(s) => {
                            let len = s.as_bytes().len();
                            if len > 0 {
                                if !recorded
                                    && let Some(meta) = &state.current_font
                                {
                                    let pos = (state.ctm * state.tm).translation();
                                    events.push(FontRunEvent {
                                        visual_pos: Point::new(pos.x, pos.y),
                                        meta: meta.clone(),
                                    });
                                    recorded = true;
                                }
                                let adv = (len as f64) * 0.52 * state.font_size * state.horiz_scale;
                                state.tm = state.tm * Affine::translate((adv, 0.0));
                            }
                        }
                        _ => {}
                    }
                }
            }
            TypedInstruction::XObject(xo) => {
                if let Some(stream) = resources.get_x_object(xo.0) {
                    let dict = stream.dict();
                    if dict.get::<Name<'_>>(SUBTYPE).as_deref() == Some(FORM)
                        && let Ok(decoded) = stream.decoded_data()
                    {
                        let child_res = dict
                            .get::<Dict<'_>>(RESOURCES)
                            .map(Resources::new)
                            .unwrap_or_else(|| resources.clone());
                        let form_matrix = dict
                            .get::<[f64; 6]>(MATRIX)
                            .map(Affine::new)
                            .unwrap_or(Affine::IDENTITY);
                        let mut child_state = StreamTrackState::new(state.ctm * form_matrix);
                        let mut child_iter = TypedIter::new(&decoded);
                        walk_stream_ops(
                            &mut child_iter,
                            &child_res,
                            page_index,
                            false,
                            &mut child_state,
                            events,
                            depth + 1,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn parse_pdf_font_meta(
    dict: &Dict<'_>,
    resource_name: Option<Vec<u8>>,
) -> PdfFontMeta {
    let font_obj_id = dict
        .obj_id()
        .map(|id| (id.obj_number, id.gen_number as u16));

    let subtype = dict
        .get::<Name<'_>>(SUBTYPE)
        .map(|n| String::from_utf8_lossy(n.as_ref()).to_string())
        .unwrap_or_else(|| "Type1".to_string());

    let mut base_font = dict
        .get::<Name<'_>>(BASE_FONT)
        .map(|n| String::from_utf8_lossy(n.as_ref()).to_string())
        .unwrap_or_default();

    // Descendant font fallback for Type0 CID fonts if needed.
    let mut desc = dict.get::<Dict<'_>>(FONT_DESC);
    if subtype == "Type0"
        && let Some(descendants) = dict.get::<Array<'_>>(DESCENDANT_FONTS)
        && let Some(cid_font) = descendants.iter::<Dict<'_>>().next()
    {
        if base_font.is_empty()
            && let Some(bf) = cid_font.get::<Name<'_>>(BASE_FONT)
        {
            base_font = String::from_utf8_lossy(bf.as_ref()).to_string();
        }
        if desc.is_none() {
            desc = cid_font.get::<Dict<'_>>(FONT_DESC);
        }
    }

    let is_subset = {
        let b = base_font.as_bytes();
        b.len() > 7 && b[6] == b'+' && b[..6].iter().all(|c| c.is_ascii_uppercase())
    };
    let clean_lower = strip_subset_prefix(&base_font).to_ascii_lowercase();

    let mut flags: i32 = 0;
    let mut font_weight: Option<i32> = None;
    let mut italic_angle: f32 = 0.0;
    let mut ascent_ratio: f32 = 0.88;

    if let Some(d) = desc {
        flags = d.get::<i32>(FLAGS).unwrap_or(0);
        font_weight = d.get::<i32>(FONT_WEIGHT);
        italic_angle = d.get::<f32>(ITALIC_ANGLE).unwrap_or(0.0);
        if let Some(asc) = d.get::<f32>(ASCENT) {
            let r = asc / 1000.0;
            if (0.45..1.3).contains(&r) {
                ascent_ratio = r;
            }
        }
    }

    let is_bold = font_weight.is_some_and(|w| w >= 600)
        || (font_weight.is_none() && (flags & (1 << 18)) != 0)
        || clean_lower.contains("bold")
        || clean_lower.contains("black")
        || clean_lower.contains("heavy")
        || clean_lower.contains("semibold")
        || clean_lower.contains("demibold")
        || clean_lower.contains("demi")
        || clean_lower.ends_with("bd")
        || clean_lower.contains("-bd");

    let is_italic = (flags & 64) != 0
        || italic_angle.abs() > 0.5
        || clean_lower.contains("italic")
        || clean_lower.contains("oblique")
        || clean_lower.contains("slant")
        || clean_lower.ends_with(",it")
        || clean_lower.ends_with("-it");

    let is_monospace = (flags & 1) != 0
        || clean_lower.contains("courier")
        || clean_lower.contains("consola")
        || clean_lower.contains("mono")
        || clean_lower.contains("fixed");

    let is_serif = (flags & 2) != 0
        || clean_lower.contains("times")
        || clean_lower.contains("georgia")
        || clean_lower.contains("cambria")
        || clean_lower.contains("garamond")
        || clean_lower.contains("palatino")
        || clean_lower.contains("serif")
        || clean_lower.contains("minion")
        || clean_lower.contains("baskerville");

    PdfFontMeta {
        font_obj_id,
        resource_name,
        base_font,
        subtype,
        is_subset,
        is_bold,
        is_italic,
        is_serif,
        is_monospace,
        ascent_ratio,
    }
}

#[derive(Debug, Clone)]
struct ExtractedGlyph {
    x: f32,
    y: f32,
    dir_x: f32,
    dir_y: f32,
    advance: f32,
    font_size: f32,
    horiz_scale: f32,
    font: FontChoice,
    font_key: String,
    color: [u8; 3],
    alpha: f32,
    text: String,
}

struct TextExtractDevice {
    page_index: usize,
    font_events: Vec<FontRunEvent>,
    event_cursor: usize,
    last_fill_sig: Option<(usize, i32, i32)>,
    opacity_stack: Vec<f32>,
    glyphs: Vec<ExtractedGlyph>,
}

impl TextExtractDevice {
    fn new(page_index: usize, font_events: Vec<FontRunEvent>) -> Self {
        Self {
            page_index,
            font_events,
            event_cursor: 0,
            last_fill_sig: None,
            opacity_stack: Vec::new(),
            glyphs: Vec::new(),
        }
    }

    fn current_group_opacity(&self) -> f32 {
        self.opacity_stack.iter().copied().product::<f32>().clamp(0.05, 1.0)
    }

    fn match_font_event(&mut self, first_pos: Point) -> Option<&PdfFontMeta> {
        if self.font_events.is_empty() {
            return None;
        }
        // Search forward from cursor for nearest matching start position.
        let mut best_idx: Option<(usize, f64)> = None;
        let search_end = (self.event_cursor + 24).min(self.font_events.len());
        for idx in self.event_cursor..search_end {
            let d = self.font_events[idx].visual_pos.distance(first_pos);
            if d < 3.0 {
                self.event_cursor = idx + 1;
                return Some(&self.font_events[idx].meta);
            }
            if best_idx.is_none_or(|(_, bd)| d < bd) {
                best_idx = Some((idx, d));
            }
        }
        // Fallback: global search across all page events within 8pt.
        for (idx, ev) in self.font_events.iter().enumerate() {
            let d = ev.visual_pos.distance(first_pos);
            if d < 6.0 && best_idx.is_none_or(|(_, bd)| d < bd) {
                best_idx = Some((idx, d));
            }
        }
        if let Some((idx, d)) = best_idx
            && d < 12.0
        {
            return Some(&self.font_events[idx].meta);
        }
        None
    }

    fn into_lines(mut self) -> Vec<DetectedTextLine> {
        if self.glyphs.is_empty() {
            return Vec::new();
        }

        // Project each glyph onto its local baseline direction (dir_x, dir_y) so 0/90/180/270-deg rotated pages group cleanly!
        self.glyphs.sort_by(|a, b| {
            let va = -a.x * a.dir_y + a.y * a.dir_x;
            let vb = -b.x * b.dir_y + b.y * b.dir_x;
            let ua = a.x * a.dir_x + a.y * a.dir_y;
            let ub = b.x * b.dir_x + b.y * b.dir_y;
            let dir_cmp = a.dir_x.total_cmp(&b.dir_x).then(a.dir_y.total_cmp(&b.dir_y));
            if (a.dir_x - b.dir_x).abs() > 0.1 || (a.dir_y - b.dir_y).abs() > 0.1 {
                dir_cmp
            } else if (va - vb).abs() <= 2.2 {
                ua.total_cmp(&ub)
            } else {
                va.total_cmp(&vb)
            }
        });

        struct LineAcc {
            dir_x: f32,
            dir_y: f32,
            min_x: f32,
            max_x: f32,
            min_y: f32,
            max_y: f32,
            baseline_v: f32,
            baseline_y: f32,
            last_u: f32,
            font_size_sum: f32,
            horiz_scale_sum: f32,
            count: usize,
            text: String,
            last_font_size: f32,
            font: FontChoice,
            font_key: String,
            color: [u8; 3],
            alpha: f32,
        }

        let mut lines: Vec<LineAcc> = Vec::new();

        for g in self.glyphs {
            if g.text.trim().is_empty() && g.text != " " {
                continue;
            }

            let u = g.x * g.dir_x + g.y * g.dir_y;
            let v = -g.x * g.dir_y + g.y * g.dir_x;

            let target_idx = lines.iter().rposition(|last| {
                let same_dir =
                    (g.dir_x - last.dir_x).abs() < 0.1 && (g.dir_y - last.dir_y).abs() < 0.1;
                let same_baseline = (v - last.baseline_v).abs()
                    <= (last.last_font_size * 0.42).max(2.5);
                let gap = u - last.last_u;
                let reasonable_gap =
                    gap >= -(last.last_font_size * 0.65) && gap <= last.last_font_size * 1.15;
                let same_style = g.font_key == last.font_key && g.color == last.color;
                same_dir && same_baseline && reasonable_gap && same_style
            });

            let gx_end = g.x + g.dir_x * g.advance;
            let gy_end = g.y + g.dir_y * g.advance;

            if let Some(idx) = target_idx {
                let last = &mut lines[idx];
                let gap = u - last.last_u;
                if gap > last.last_font_size * 0.22
                    && !last.text.ends_with(' ')
                    && g.text != " "
                {
                    last.text.push(' ');
                }
                last.text.push_str(&g.text);
                last.min_x = last.min_x.min(g.x).min(gx_end);
                last.max_x = last.max_x.max(g.x).max(gx_end);
                last.min_y = last.min_y.min(g.y).min(gy_end);
                last.max_y = last.max_y.max(g.y).max(gy_end);
                last.last_u = u + g.advance;
                last.font_size_sum += g.font_size;
                last.horiz_scale_sum += g.horiz_scale;
                last.count += 1;
                last.last_font_size = g.font_size;
                continue;
            }

            if g.text.trim().is_empty() {
                continue;
            }

            lines.push(LineAcc {
                dir_x: g.dir_x,
                dir_y: g.dir_y,
                min_x: g.x.min(gx_end),
                max_x: g.x.max(gx_end),
                min_y: g.y.min(gy_end),
                max_y: g.y.max(gy_end),
                baseline_v: v,
                baseline_y: g.y,
                last_u: u + g.advance,
                font_size_sum: g.font_size,
                horiz_scale_sum: g.horiz_scale,
                count: 1,
                text: g.text,
                last_font_size: g.font_size,
                font: g.font,
                font_key: g.font_key,
                color: g.color,
                alpha: g.alpha,
            });
        }

        lines
            .into_iter()
            .filter_map(|acc| {
                let trimmed = acc.text.trim().to_string();
                if trimmed.is_empty() {
                    return None;
                }
                let avg_fs = (acc.font_size_sum / acc.count as f32).clamp(1.0, 400.0);
                let avg_hs = (acc.horiz_scale_sum / acc.count as f32).clamp(0.25, 4.0);
                let ascent_ratio = font_choice_ascent_ratio(&acc.font);
                let pad_left = 0.6;
                let pad_right = if acc.font.is_italic() {
                    (avg_fs * 0.16).max(1.2)
                } else {
                    0.8
                };

                let (x, y, w, h) = if acc.dir_x.abs() >= acc.dir_y.abs() {
                    // Horizontal text (0° or 180°).
                    let top = (acc.baseline_y - avg_fs * (ascent_ratio + 0.03)).max(0.0);
                    let width = (acc.max_x - acc.min_x + pad_left + pad_right).max(6.0);
                    let height = (avg_fs * 1.24).max(6.0);
                    (acc.min_x - pad_left, top, width, height)
                } else {
                    // Vertical rotated text (90° or 270°).
                    let left = (acc.min_x - avg_fs * ascent_ratio * 0.5).max(0.0);
                    let top = (acc.min_y - pad_left).max(0.0);
                    let width = (avg_fs * 1.25).max(8.0);
                    let height = (acc.max_y - acc.min_y + pad_left + pad_right).max(8.0);
                    (left, top, width, height)
                };

                Some(DetectedTextLine {
                    visual_rect: [x, y, w, h],
                    baseline_y: acc.baseline_y,
                    text: trimmed,
                    estimated_font_size: avg_fs,
                    horiz_scale: avg_hs,
                    detected_font: acc.font,
                    detected_color: acc.color,
                    detected_alpha: acc.alpha,
                    detected_bg_color: [255, 255, 255],
                })
            })
            .collect()
    }
}

impl<'a> Device<'a> for TextExtractDevice {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, draw_mode: &DrawMode) {
        if matches!(draw_mode, DrawMode::Fill(_) | DrawMode::FillAndStroke(_, _))
            && let Paint::Color(c) = &props.paint
        {
            let [r, g, b, a] = c.to_rgba().to_rgba8();
            if a > 230 && r >= 245 && g >= 245 && b >= 245 {
                let bbox = (props.transform * path).bounding_box();
                if bbox.width() > 2.0 && bbox.height() > 2.0 {
                    self.glyphs.retain(|gl| {
                        let cx = f64::from(gl.x + gl.dir_x * gl.advance * 0.5);
                        let cy = f64::from(gl.y - gl.dir_x * gl.font_size * 0.3);
                        !bbox.contains(Point::new(cx, cy))
                    });
                }
            }
        }
    }

    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, opacity: f32, _: Option<SoftMask<'a>>, _: BlendMode) {
        self.opacity_stack.push(opacity);
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {
        self.opacity_stack.pop();
    }

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        let glyphs_slice = glyph_run.glyphs();
        if glyphs_slice.is_empty() {
            return;
        }

        // Deduplicate FillAndStroke (2 Tr), where hayro invokes Fill then Stroke on identical glyphs.
        let first_t = props.transform * glyphs_slice[0].transform();
        let first_pos = first_t.translation();
        let sig = (
            glyphs_slice.len(),
            (first_pos.x * 10.0).round() as i32,
            (first_pos.y * 10.0).round() as i32,
        );
        match draw_mode {
            DrawMode::Fill(_) => {
                self.last_fill_sig = Some(sig);
            }
            DrawMode::Stroke(_) => {
                if self.last_fill_sig == Some(sig) {
                    return;
                }
            }
            DrawMode::FillAndStroke(_, _) | DrawMode::Invisible => {}
        }

        let group_opacity = self.current_group_opacity();
        let (color, alpha) = match &props.paint {
            Paint::Color(c) => {
                let [r, g, b, a] = c.to_rgba().to_rgba8();
                let eff_a = ((f32::from(a) / 255.0) * group_opacity).clamp(0.05, 1.0);
                let final_a = if props.soft_mask.is_some() { -1.0 } else { eff_a };
                ([r, g, b], final_a)
            }
            Paint::Pattern(_) => ([0, 0, 0], -1.0),
        };

        let matched_meta = self
            .match_font_event(Point::new(first_pos.x, first_pos.y))
            .cloned();

        for glyph in glyphs_slice {
            let Some(unicode) = glyph.as_unicode() else {
                continue;
            };
            let text = match unicode {
                BfString::Char(ch) => {
                    if ch.is_control() {
                        continue;
                    }
                    ch.to_string()
                }
                BfString::String(s) => s,
            };

            let t = props.transform * glyph.transform();
            let [a, b, c, d, e, f] = t.as_coeffs();
            let font_size = ((c * c + d * d).sqrt() * 1000.0).clamp(1.0, 400.0) as f32;
            let horiz_px_scale = (a * a + b * b).sqrt() as f32;
            let horiz_scale = ((horiz_px_scale * 1000.0) / font_size).clamp(0.25, 4.0);

            let dir_len = (a * a + b * b).sqrt().max(1e-9);
            let dir_x = (a / dir_len) as f32;
            let dir_y = (b / dir_len) as f32;

            // Detect faux italic from sheared text matrix perpendicular to baseline.
            let matrix_italic = {
                let cross = a * d - b * c;
                let dot = a * c + b * d;
                cross.abs() > 1e-9 && (dot / cross).abs() > 0.08
            };

            let (advance, font, font_key) = match &**glyph {
                Glyph::Outline(outline) => {
                    let adv = outline
                        .advance_width()
                        .map(|w| (w * horiz_px_scale).max(font_size * 0.15))
                        .unwrap_or_else(|| {
                            (font_size * 0.55) * (text.chars().count().max(1) as f32)
                        });

                    let outline_fd = outline.font_data();
                    let (font_choice, key) = resolve_glyph_font_choice(
                        self.page_index,
                        matched_meta.as_ref(),
                        outline_fd.as_ref(),
                        matrix_italic,
                    );
                    (adv, font_choice, key)
                }
                Glyph::Type3(t3) => {
                    let adv = t3
                        .advance_width()
                        .map(|w| (w * horiz_px_scale).max(font_size * 0.15))
                        .unwrap_or_else(|| font_size * 0.55);
                    let (font_choice, key) = resolve_glyph_font_choice(
                        self.page_index,
                        matched_meta.as_ref(),
                        None,
                        matrix_italic,
                    );
                    (adv, font_choice, key)
                }
            };

            self.glyphs.push(ExtractedGlyph {
                x: e as f32,
                y: f as f32,
                dir_x,
                dir_y,
                advance,
                font_size,
                horiz_scale,
                font,
                font_key,
                color,
                alpha,
                text,
            });
        }
    }
}

fn resolve_glyph_font_choice(
    page_index: usize,
    meta: Option<&PdfFontMeta>,
    outline_fd: Option<&hayro::hayro_interpret::font::OutlineFontData>,
    matrix_italic: bool,
) -> (FontChoice, String) {
    // When OutlineFontData is present, check if matched_meta actually matches the same font family;
    // if spatial tracking drifted to a neighbor event, prefer OutlineFontData's authoritative identity!
    let meta_matches_outline = match (meta, outline_fd) {
        (Some(m), Some(fd)) => {
            let m_clean = crate::fonts::normalize_font_key(&m.base_font);
            let fd_clean = fd
                .postscript_name
                .as_deref()
                .map(crate::fonts::normalize_font_key)
                .unwrap_or_default();
            fd_clean.is_empty() || m_clean == fd_clean || m_clean.contains(&fd_clean) || fd_clean.contains(&m_clean)
        }
        (Some(_), None) => true,
        _ => false,
    };

    if let Some(m) = meta
        && meta_matches_outline
    {
        let mut base_font = m.base_font.clone();
        if base_font.is_empty()
            && let Some(fd) = outline_fd
            && let Some(ps) = &fd.postscript_name
        {
            base_font = ps.clone();
        }
        let is_bold = m.is_bold
            || outline_fd.is_some_and(|fd| {
                fd.weight.is_some_and(|w| w >= 600)
                    || fd.postscript_name.as_deref().is_some_and(|p| {
                        let pl = p.to_ascii_lowercase();
                        pl.contains("bold") || pl.contains("black") || pl.contains("heavy")
                    })
            });
        let is_italic = m.is_italic
            || matrix_italic
            || outline_fd.is_some_and(|fd| fd.is_italic);
        let is_serif = m.is_serif || outline_fd.is_some_and(|fd| fd.is_serif);
        let is_monospace = m.is_monospace || outline_fd.is_some_and(|fd| fd.is_monospace);

        let embedded_sfnt = outline_fd.map(|fd| {
            let data: &[u8] = fd.data.as_ref().as_ref();
            std::sync::Arc::new(data.to_vec())
        });

        let mut ascent_ratio = m.ascent_ratio;
        if let Some(sys) = find_matching_system_font(&base_font, is_bold, is_italic)
            && let Some(loaded) = load_metrics_for_postscript(&sys.postscript_name)
        {
            let r = loaded.ascent as f32 / 1000.0;
            if (0.4..1.3).contains(&r) {
                ascent_ratio = r;
            }
        }

        let key = format!(
            "{:?}:{}:{}:{}",
            m.font_obj_id, base_font, is_bold, is_italic
        );

        let orig = OriginalPdfFontRef {
            page_index,
            font_obj_id: m.font_obj_id,
            resource_name: m.resource_name.clone(),
            base_font,
            subtype: m.subtype.clone(),
            is_subset: m.is_subset,
            is_bold,
            is_italic,
            is_serif,
            is_monospace,
            ascent_ratio,
            embedded_sfnt,
        };
        return (FontChoice::Original(orig), key);
    }

    // Fallback if stream tracking couldn't correlate an event (e.g. unusual XObject).
    if let Some(fd) = outline_fd {
        let ps = fd.postscript_name.as_deref().unwrap_or("");
        let ps_lower = ps.to_ascii_lowercase();
        let is_bold = fd.weight.is_some_and(|w| w >= 600)
            || ps_lower.contains("bold")
            || ps_lower.contains("black")
            || ps_lower.contains("heavy");
        let is_italic = fd.is_italic
            || matrix_italic
            || ps_lower.contains("italic")
            || ps_lower.contains("oblique");

        if let Some(std_f) =
            match_standard_pdf_font(ps, is_bold, is_italic, false, false)
        {
            return (
                FontChoice::Standard(std_f),
                format!("std:{}", std_f.label()),
            );
        }
        if let Some(sys) = find_matching_system_font(ps, is_bold, is_italic) {
            return (
                sys.to_font_choice(),
                format!("sys:{}", sys.normalized_ps),
            );
        }
        let std_f = StandardPdfFont::from_style(fd.is_monospace, fd.is_serif, is_bold, is_italic);
        return (
            FontChoice::Standard(std_f),
            format!("std:{}", std_f.label()),
        );
    }

    let std_f = StandardPdfFont::from_style(false, false, false, matrix_italic);
    (
        FontChoice::Standard(std_f),
        format!("std:{}", std_f.label()),
    )
}

#[allow(dead_code)]
fn _rect_keep(_: PdfRect, _: Name<'_>) {}

use crate::fonts::{
    char_to_winansi_byte, font_choice_ascent_ratio, load_metrics_for_postscript,
    measure_text_width, normalize_font_key, resolve_fallback_font_choice,
};
use crate::model::{
    CoverMode, FontChoice, FormField, FormFieldKind, OverlayItem, OverlayKind,
    StandardPdfFont, TextAlign, wrap_text_lines,
};
use anyhow::{Context, Result};
use hayro::kurbo::{Affine, Point};
use lopdf::content::{Content, Operation};
use lopdf::{
    Dictionary, Document, Encoding, Object, ObjectId, Stream, StringFormat, decode_text_string,
    text_string,
};
use skrifa::MetadataProvider;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Extract all AcroForm widget fields across all pages using `lopdf`,
/// using `hayro`'s page transforms so visual coordinates match the rendered canvas exactly.
pub fn extract_form_fields(bytes: &[u8], page_transforms: &[Affine]) -> Result<Vec<FormField>> {
    let doc = Document::load_mem(bytes).context("Error leyendo estructura PDF con lopdf")?;
    let pages = doc.get_pages();
    let mut fields = Vec::new();

    for (page_idx, (_page_num, page_id)) in pages.into_iter().enumerate() {
        let Some(&pdf_to_visual) = page_transforms.get(page_idx) else {
            continue;
        };

        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };

        let Ok(annots_obj) = page_dict.get(b"Annots") else {
            continue;
        };

        let annots = match annots_obj {
            Object::Reference(id) => doc
                .get_object(*id)
                .and_then(Object::as_array)
                .map(|a| a.as_slice())
                .unwrap_or(&[]),
            Object::Array(arr) => arr.as_slice(),
            _ => &[],
        };

        for annot in annots {
            let Ok(annot_id) = annot.as_reference() else {
                continue;
            };
            let Ok(widget) = doc.get_dictionary(annot_id) else {
                continue;
            };

            if widget.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
                continue;
            }

            let Some(pdf_rect) = read_rect(widget, &doc) else {
                continue;
            };

            if (pdf_rect[2] - pdf_rect[0]).abs() < 1.0 || (pdf_rect[3] - pdf_rect[1]).abs() < 1.0
            {
                continue;
            }

            let parent_id = widget.get(b"Parent").and_then(Object::as_reference).ok();
            let ft = resolve_inherited_name(annot_id, b"FT", &doc);
            let Some(ft) = ft else {
                continue;
            };

            let name = build_field_name(annot_id, &doc);
            let ff = resolve_inherited_int(annot_id, b"Ff", &doc).unwrap_or(0);
            let da = resolve_inherited_text(annot_id, b"DA", &doc)
                .or_else(|| extract_acroform_default_da(&doc))
                .unwrap_or_default();
            let font_size = parse_da_font_size(&da).unwrap_or(11.0);

            let visual_rect = pdf_rect_to_visual(pdf_rect, pdf_to_visual);

            let (kind, value) = match ft.as_slice() {
                b"Tx" => {
                    let val = resolve_inherited_text(annot_id, b"V", &doc).unwrap_or_default();
                    (FormFieldKind::Text, val)
                }
                b"Btn" => {
                    if (ff & (1 << 16)) != 0 {
                        continue;
                    }
                    let export_value = detect_checkbox_export_value(widget, &doc);
                    let current = widget
                        .get(b"AS")
                        .and_then(Object::as_name)
                        .ok()
                        .map(|n| String::from_utf8_lossy(n).to_string())
                        .or_else(|| resolve_inherited_name_string(annot_id, b"V", &doc))
                        .unwrap_or_else(|| "Off".to_string());
                    (FormFieldKind::Checkbox { export_value }, current)
                }
                b"Ch" => {
                    let options = extract_choice_options(annot_id, &doc);
                    let val = resolve_inherited_text(annot_id, b"V", &doc).unwrap_or_default();
                    (FormFieldKind::Choice { options }, val)
                }
                _ => continue,
            };

            let multiline = (ff & (1 << 12)) != 0;

            fields.push(FormField {
                id: annot_id,
                parent_id,
                name: if name.is_empty() {
                    format!("campo_{}_{}", annot_id.0, annot_id.1)
                } else {
                    name
                },
                kind,
                page_index: page_idx,
                visual_rect,
                pdf_rect,
                value: value.clone(),
                original_value: value,
                font_size,
                default_appearance: da,
                multiline,
            });
        }
    }

    Ok(fields)
}

/// Apply all form field modifications and page overlays to the PDF bytes and return new PDF bytes.
pub fn apply_edits_to_bytes(
    original_bytes: &[u8],
    form_fields: &[FormField],
    overlays: &[OverlayItem],
    page_transforms: &[Affine],
) -> Result<Vec<u8>> {
    let mut doc =
        Document::load_mem(original_bytes).context("No se pudo cargar el PDF para guardar")?;

    apply_form_edits(&mut doc, form_fields)?;
    apply_overlay_edits(&mut doc, overlays, page_transforms)?;

    let mut output = Vec::new();
    doc.save_to(&mut output)
        .context("Error serializando el PDF modificado")?;
    Ok(output)
}

/// Save modified PDF directly to disk.
pub fn save_pdf_file(
    path: &Path,
    original_bytes: &[u8],
    form_fields: &[FormField],
    overlays: &[OverlayItem],
    page_transforms: &[Affine],
) -> Result<Vec<u8>> {
    let bytes = apply_edits_to_bytes(original_bytes, form_fields, overlays, page_transforms)?;
    std::fs::write(path, &bytes)
        .with_context(|| format!("No se pudo escribir {}", path.display()))?;
    Ok(bytes)
}

fn apply_form_edits(doc: &mut Document, form_fields: &[FormField]) -> Result<()> {
    let mut any_changed = false;

    for field in form_fields {
        if field.value == field.original_value {
            continue;
        }
        any_changed = true;

        let value_target = field.parent_id.unwrap_or(field.id);

        match &field.kind {
            FormFieldKind::Text | FormFieldKind::Choice { .. } => {
                let encoded_val = text_string(&field.value);
                if let Ok(dict) = doc.get_object_mut(value_target).and_then(Object::as_dict_mut) {
                    dict.set("V", encoded_val.clone());
                }
                if value_target != field.id
                    && let Ok(wdict) = doc.get_object_mut(field.id).and_then(Object::as_dict_mut)
                {
                    wdict.set("V", encoded_val);
                }

                let ap_stream_id = build_text_widget_appearance(doc, field);
                if let Ok(wdict) = doc.get_object_mut(field.id).and_then(Object::as_dict_mut) {
                    let mut ap = Dictionary::new();
                    ap.set("N", Object::Reference(ap_stream_id));
                    wdict.set("AP", ap);
                }
            }
            FormFieldKind::Checkbox { export_value } => {
                let state_name = if field.is_checked() {
                    export_value.as_bytes().to_vec()
                } else {
                    b"Off".to_vec()
                };

                if let Ok(dict) = doc.get_object_mut(value_target).and_then(Object::as_dict_mut) {
                    dict.set("V", Object::Name(state_name.clone()));
                }

                let (on_id, off_id) = build_checkbox_appearances(doc, field);
                if let Ok(wdict) = doc.get_object_mut(field.id).and_then(Object::as_dict_mut) {
                    wdict.set("AS", Object::Name(state_name));
                    let mut n_states = Dictionary::new();
                    n_states.set(export_value.as_bytes(), Object::Reference(on_id));
                    n_states.set("Off", Object::Reference(off_id));
                    let mut ap = Dictionary::new();
                    ap.set("N", n_states);
                    wdict.set("AP", ap);
                }
            }
        }
    }

    if any_changed {
        let acroform_ref = doc
            .catalog()
            .ok()
            .and_then(|c| c.get(b"AcroForm").ok())
            .cloned();

        if let Some(Object::Reference(id)) = acroform_ref {
            if let Ok(af) = doc.get_object_mut(id).and_then(Object::as_dict_mut) {
                af.set("NeedAppearances", Object::Boolean(true));
            }
        } else if let Ok(cat) = doc.catalog_mut()
            && let Ok(Object::Dictionary(af)) = cat.get_mut(b"AcroForm")
        {
            af.set("NeedAppearances", Object::Boolean(true));
        }
    }

    Ok(())
}

fn build_checkbox_appearances(doc: &mut Document, field: &FormField) -> (ObjectId, ObjectId) {
    let w = (field.pdf_rect[2] - field.pdf_rect[0]).abs().max(8.0);
    let h = (field.pdf_rect[3] - field.pdf_rect[1]).abs().max(8.0);

    let off_ops = vec![
        Operation::new("q", vec![]),
        Operation::new("g", vec![Object::Real(1.0)]),
        Operation::new(
            "re",
            vec![
                Object::Real(0.5),
                Object::Real(0.5),
                Object::Real((w - 1.0).max(2.0)),
                Object::Real((h - 1.0).max(2.0)),
            ],
        ),
        Operation::new("f", vec![]),
        Operation::new("G", vec![Object::Real(0.2)]),
        Operation::new("w", vec![Object::Real(1.0)]),
        Operation::new(
            "re",
            vec![
                Object::Real(0.5),
                Object::Real(0.5),
                Object::Real((w - 1.0).max(2.0)),
                Object::Real((h - 1.0).max(2.0)),
            ],
        ),
        Operation::new("S", vec![]),
        Operation::new("Q", vec![]),
    ];

    let mut on_ops = off_ops.clone();
    on_ops.pop();
    on_ops.extend([
        Operation::new("G", vec![Object::Real(0.0)]),
        Operation::new("w", vec![Object::Real((w.min(h) * 0.14).clamp(1.2, 2.8))]),
        Operation::new("J", vec![Object::Integer(1)]),
        Operation::new("j", vec![Object::Integer(1)]),
        Operation::new("m", vec![Object::Real(w * 0.22), Object::Real(h * 0.48)]),
        Operation::new("l", vec![Object::Real(w * 0.43), Object::Real(h * 0.24)]),
        Operation::new("l", vec![Object::Real(w * 0.78), Object::Real(h * 0.76)]),
        Operation::new("S", vec![]),
        Operation::new("Q", vec![]),
    ]);

    let make_xobj = |ops: Vec<Operation>| -> Stream {
        let bytes = Content { operations: ops }.encode().unwrap_or_default();
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", Object::Name(b"Form".to_vec()));
        dict.set("FormType", Object::Integer(1));
        dict.set(
            "BBox",
            vec![
                Object::Real(0.0),
                Object::Real(0.0),
                Object::Real(w),
                Object::Real(h),
            ],
        );
        Stream::new(dict, bytes)
    };

    let on_id = doc.add_object(Object::Stream(make_xobj(on_ops)));
    let off_id = doc.add_object(Object::Stream(make_xobj(off_ops)));
    (on_id, off_id)
}

struct ParsedDa {
    font_name: Vec<u8>,
    font_size: f32,
    color_op: Option<Operation>,
}

fn parse_da(da: &str, fallback_size: f32) -> ParsedDa {
    let tokens: Vec<&str> = da.split_whitespace().collect();
    let mut font_name = b"Helv".to_vec();
    let mut font_size = fallback_size;
    let mut color_op = None;

    for i in 0..tokens.len() {
        if tokens[i] == "Tf" && i >= 2 {
            let fname = tokens[i - 2].trim_start_matches('/');
            if !fname.is_empty() {
                font_name = fname.as_bytes().to_vec();
            }
            if let Ok(sz) = tokens[i - 1].parse::<f32>()
                && sz > 0.5
            {
                font_size = sz;
            }
        } else if tokens[i] == "g" && i >= 1 {
            if let Ok(g) = tokens[i - 1].parse::<f32>() {
                color_op = Some(Operation::new("g", vec![Object::Real(g)]));
            }
        } else if tokens[i] == "rg" && i >= 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                tokens[i - 3].parse::<f32>(),
                tokens[i - 2].parse::<f32>(),
                tokens[i - 1].parse::<f32>(),
            ) {
                color_op = Some(Operation::new(
                    "rg",
                    vec![Object::Real(r), Object::Real(g), Object::Real(b)],
                ));
            }
        } else if tokens[i] == "k"
            && i >= 4
            && let (Ok(c), Ok(m), Ok(y), Ok(k)) = (
                tokens[i - 4].parse::<f32>(),
                tokens[i - 3].parse::<f32>(),
                tokens[i - 2].parse::<f32>(),
                tokens[i - 1].parse::<f32>(),
            )
        {
            color_op = Some(Operation::new(
                "k",
                vec![
                    Object::Real(c),
                    Object::Real(m),
                    Object::Real(y),
                    Object::Real(k),
                ],
            ));
        }
    }

    ParsedDa {
        font_name,
        font_size,
        color_op,
    }
}

fn find_acroform_dr_font(doc: &Document, font_name: &[u8]) -> Option<Object> {
    let catalog = doc.catalog().ok()?;
    let acroform = catalog.get_deref(b"AcroForm", doc).ok()?.as_dict().ok()?;
    let dr = acroform.get_deref(b"DR", doc).ok()?.as_dict().ok()?;
    let fonts = dr.get_deref(b"Font", doc).ok()?.as_dict().ok()?;
    fonts.get(font_name).ok().cloned()
}

fn build_text_widget_appearance(doc: &mut Document, field: &FormField) -> ObjectId {
    let w = (field.pdf_rect[2] - field.pdf_rect[0]).abs().max(4.0);
    let h = (field.pdf_rect[3] - field.pdf_rect[1]).abs().max(4.0);
    let fallback_fs = if field.font_size > 1.0 {
        field.font_size
    } else {
        (h * 0.65).clamp(7.0, 14.0)
    };
    let parsed_da = parse_da(&field.default_appearance, fallback_fs);
    let fs = parsed_da.font_size;

    // Preserve the AcroForm /DR font if it exists; otherwise fall back to /Helv.
    let existing_dr_font = find_acroform_dr_font(doc, &parsed_da.font_name);
    let font_res_name = if existing_dr_font.is_some() {
        parsed_da.font_name.clone()
    } else {
        b"Helv".to_vec()
    };

    let mut ops = Vec::new();
    ops.push(Operation::new("BMC", vec![Object::Name(b"Tx".to_vec())]));
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "re",
        vec![
            Object::Real(1.0),
            Object::Real(1.0),
            Object::Real((w - 2.0).max(1.0)),
            Object::Real((h - 2.0).max(1.0)),
        ],
    ));
    ops.push(Operation::new("W", vec![]));
    ops.push(Operation::new("n", vec![]));
    ops.push(Operation::new("BT", vec![]));
    ops.push(Operation::new(
        "Tf",
        vec![Object::Name(font_res_name.clone()), Object::Real(fs)],
    ));
    ops.push(
        parsed_da
            .color_op
            .unwrap_or_else(|| Operation::new("g", vec![Object::Real(0.0)])),
    );

    let fallback_choice = FontChoice::Standard(StandardPdfFont::Helvetica);
    let lines = if field.multiline {
        wrap_text_lines(&field.value, w - 4.0, &fallback_choice, fs, 1.0, false)
    } else {
        vec![field.value.replace('\n', " ")]
    };

    let line_height = fs * 1.2;
    let start_y = if field.multiline {
        (h - fs - 3.0).max(2.0)
    } else {
        ((h - fs) * 0.5 + fs * 0.15).max(2.0)
    };

    for (idx, line) in lines.iter().enumerate() {
        let ty = start_y - (idx as f32) * line_height;
        if ty < -fs {
            break;
        }
        ops.push(Operation::new(
            "Tm",
            vec![
                Object::Real(1.0),
                Object::Real(0.0),
                Object::Real(0.0),
                Object::Real(1.0),
                Object::Real(3.0),
                Object::Real(ty),
            ],
        ));
        let encoded = encode_winansi(line);
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(encoded, StringFormat::Literal)],
        ));
    }

    ops.push(Operation::new("ET", vec![]));
    ops.push(Operation::new("Q", vec![]));
    ops.push(Operation::new("EMC", vec![]));

    let stream_bytes = Content { operations: ops }.encode().unwrap_or_default();

    let mut font_dict = Dictionary::new();
    if let Some(dr_font_obj) = existing_dr_font {
        font_dict.set(font_res_name, dr_font_obj);
    } else {
        let mut helv_dict = Dictionary::new();
        helv_dict.set("Type", Object::Name(b"Font".to_vec()));
        helv_dict.set("Subtype", Object::Name(b"Type1".to_vec()));
        helv_dict.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        helv_dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        font_dict.set("Helv", helv_dict);
    }

    let mut resources = Dictionary::new();
    resources.set("Font", font_dict);

    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Form".to_vec()));
    dict.set("FormType", Object::Integer(1));
    dict.set(
        "BBox",
        vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(w),
            Object::Real(h),
        ],
    );
    dict.set("Resources", resources);

    doc.add_object(Object::Stream(Stream::new(dict, stream_bytes)))
}

struct PreparedTextFont {
    resource_name: Vec<u8>,
    add_to_page_resources: Option<(Vec<u8>, ObjectId)>,
    encoded_lines: Vec<(Vec<u8>, StringFormat)>,
}

fn apply_overlay_edits(
    doc: &mut Document,
    overlays: &[OverlayItem],
    page_transforms: &[Affine],
) -> Result<()> {
    if overlays.is_empty() {
        return Ok(());
    }

    let pages: BTreeMap<u32, ObjectId> = doc.get_pages();
    let page_ids: Vec<ObjectId> = pages.into_values().collect();

    let mut by_page: HashMap<usize, Vec<&OverlayItem>> = HashMap::new();
    for item in overlays {
        by_page.entry(item.page_index).or_default().push(item);
    }

    let mut created_font_cache: HashMap<String, (Vec<u8>, ObjectId, bool, Option<HashMap<char, u16>>)> =
        HashMap::new();

    for (page_idx, items) in by_page {
        let Some(&page_id) = page_ids.get(page_idx) else {
            continue;
        };
        let Some(&pdf_to_visual) = page_transforms.get(page_idx) else {
            continue;
        };

        let mut page_font_additions: Vec<(Vec<u8>, ObjectId)> = Vec::new();
        let mut page_gs_additions: Vec<(Vec<u8>, ObjectId)> = Vec::new();
        let mut prepared_per_item: Vec<Option<PreparedTextFont>> = Vec::with_capacity(items.len());

        for item in &items {
            if item.kind != OverlayKind::TextBox || item.text.is_empty() {
                prepared_per_item.push(None);
                continue;
            }

            if item.text_alpha < 0.995 {
                let pct = (item.text_alpha * 100.0).round().clamp(5.0, 99.0) as u32;
                let gs_name = format!("GS_ED_{pct}").into_bytes();
                if !page_gs_additions.iter().any(|(n, _)| n == &gs_name) {
                    let mut gs_dict = Dictionary::new();
                    gs_dict.set("Type", Object::Name(b"ExtGState".to_vec()));
                    gs_dict.set("ca", Object::Real(item.text_alpha.clamp(0.05, 1.0)));
                    gs_dict.set("CA", Object::Real(item.text_alpha.clamp(0.05, 1.0)));
                    let gs_id = doc.add_object(Object::Dictionary(gs_dict));
                    page_gs_additions.push((gs_name, gs_id));
                }
            }

            let lines = wrap_text_lines(
                &item.text,
                item.width,
                &item.font,
                item.font_size,
                item.horiz_scale,
                item.exact_baseline,
            );

            let prep = prepare_font_for_item(
                doc,
                page_id,
                &item.font,
                &lines,
                &mut created_font_cache,
            );
            if let Some((ref rname, oid)) = prep.add_to_page_resources
                && !page_font_additions.iter().any(|(n, _)| n == rname)
            {
                page_font_additions.push((rname.clone(), oid));
            }
            prepared_per_item.push(Some(prep));
        }

        if !page_font_additions.is_empty() || !page_gs_additions.is_empty() {
            ensure_page_resources(doc, page_id, &page_font_additions, &page_gs_additions)?;
        }
        wrap_existing_page_state(doc, page_id)?;

        let visual_to_pdf = pdf_to_visual.inverse();
        let mut ops = Vec::new();

        for (item, prep_opt) in items.iter().zip(prepared_per_item.into_iter()) {
            ops.push(Operation::new("q", vec![]));

            let cover_rect = match item.cover_mode {
                CoverMode::OriginalTextOnly(r) => Some(r),
                CoverMode::FullBox => Some([item.x, item.y, item.width, item.height]),
                CoverMode::None => None,
            };

            if let Some([cx, cy, cw, ch]) = cover_rect {
                let [r, g, b] = item.bg_color;
                ops.push(Operation::new(
                    "rg",
                    vec![
                        Object::Real(f32::from(r) / 255.0),
                        Object::Real(f32::from(g) / 255.0),
                        Object::Real(f32::from(b) / 255.0),
                    ],
                ));

                let p0 = visual_to_pdf * Point::new(f64::from(cx), f64::from(cy));
                let p1 = visual_to_pdf * Point::new(f64::from(cx + cw), f64::from(cy));
                let p2 = visual_to_pdf * Point::new(f64::from(cx + cw), f64::from(cy + ch));
                let p3 = visual_to_pdf * Point::new(f64::from(cx), f64::from(cy + ch));

                ops.push(Operation::new(
                    "m",
                    vec![Object::Real(p0.x as f32), Object::Real(p0.y as f32)],
                ));
                ops.push(Operation::new(
                    "l",
                    vec![Object::Real(p1.x as f32), Object::Real(p1.y as f32)],
                ));
                ops.push(Operation::new(
                    "l",
                    vec![Object::Real(p2.x as f32), Object::Real(p2.y as f32)],
                ));
                ops.push(Operation::new(
                    "l",
                    vec![Object::Real(p3.x as f32), Object::Real(p3.y as f32)],
                ));
                ops.push(Operation::new("h", vec![]));
                ops.push(Operation::new("f", vec![]));
            }

            if let Some(prep) = prep_opt {
                let lines = wrap_text_lines(
                    &item.text,
                    item.width,
                    &item.font,
                    item.font_size,
                    item.horiz_scale,
                    item.exact_baseline,
                );
                let line_height = item.font_size * 1.22;
                let ascent = font_choice_ascent_ratio(&item.font);
                let top_pad = if item.exact_baseline { 0.0 } else { 2.0 };
                let left_pad = if item.exact_baseline { 0.5 } else { 2.0 };

                let origin = visual_to_pdf * Point::new(0.0, 0.0);
                let unit_x = visual_to_pdf * Point::new(1.0, 0.0);
                let unit_up = visual_to_pdf * Point::new(0.0, -1.0);
                let ax = ((unit_x.x - origin.x) as f32) * item.horiz_scale;
                let ay = ((unit_x.y - origin.y) as f32) * item.horiz_scale;
                let bx = (unit_up.x - origin.x) as f32;
                let by = (unit_up.y - origin.y) as f32;

                if item.text_alpha < 0.995 {
                    let pct = (item.text_alpha * 100.0).round().clamp(5.0, 99.0) as u32;
                    let gs_name = format!("GS_ED_{pct}").into_bytes();
                    ops.push(Operation::new("gs", vec![Object::Name(gs_name)]));
                }

                ops.push(Operation::new("BT", vec![]));
                ops.push(Operation::new(
                    "Tf",
                    vec![
                        Object::Name(prep.resource_name),
                        Object::Real(item.font_size),
                    ],
                ));
                let [tr, tg, tb] = item.text_color;
                ops.push(Operation::new(
                    "rg",
                    vec![
                        Object::Real(f32::from(tr) / 255.0),
                        Object::Real(f32::from(tg) / 255.0),
                        Object::Real(f32::from(tb) / 255.0),
                    ],
                ));

                for (idx, (line_str, (encoded_bytes, str_fmt))) in
                    lines.iter().zip(prep.encoded_lines.into_iter()).enumerate()
                {
                    let vis_baseline_y =
                        item.y + top_pad + item.font_size * ascent + (idx as f32) * line_height;
                    // For single-line exact replacements, allow wrapped overflow rather than silently dropping lines;
                    // for multi-line user boxes, clip only past generous bottom margin.
                    if !item.exact_baseline
                        && vis_baseline_y > item.y + item.height + item.font_size * 0.45
                    {
                        break;
                    }

                    let line_w =
                        measure_text_width(line_str, &item.font, item.font_size) * item.horiz_scale;
                    let vis_x = match item.align {
                        TextAlign::Left => item.x + left_pad,
                        TextAlign::Center => item.x + ((item.width - line_w) * 0.5).max(left_pad),
                        TextAlign::Right => item.x + (item.width - line_w - left_pad).max(left_pad),
                    };

                    let pos =
                        visual_to_pdf * Point::new(f64::from(vis_x), f64::from(vis_baseline_y));
                    ops.push(Operation::new(
                        "Tm",
                        vec![
                            Object::Real(ax),
                            Object::Real(ay),
                            Object::Real(bx),
                            Object::Real(by),
                            Object::Real(pos.x as f32),
                            Object::Real(pos.y as f32),
                        ],
                    ));
                    ops.push(Operation::new(
                        "Tj",
                        vec![Object::String(encoded_bytes, str_fmt)],
                    ));
                }

                ops.push(Operation::new("ET", vec![]));
            }

            ops.push(Operation::new("Q", vec![]));
        }

        let content_bytes = Content { operations: ops }.encode()?;
        doc.add_page_contents(page_id, content_bytes)?;
    }

    Ok(())
}

fn prepare_font_for_item(
    doc: &mut Document,
    page_id: ObjectId,
    choice: &FontChoice,
    lines: &[String],
    created_cache: &mut HashMap<String, (Vec<u8>, ObjectId, bool, Option<HashMap<char, u16>>)>,
) -> PreparedTextFont {
    let needs_non_winansi = lines
        .iter()
        .any(|l| l.chars().any(|ch| char_to_winansi_byte(ch).is_none()));

    // Level 1: If FontChoice::Original has a font_obj_id, try reusing the PDF's exact original /Font dictionary!
    if let FontChoice::Original(orig) = choice
        && let Some((obj_num, gen_num)) = orig.font_obj_id
    {
        let font_oid: ObjectId = (obj_num, gen_num);
        if let Some(reused) = try_reuse_original_pdf_font(
            doc,
            page_id,
            font_oid,
            orig.resource_name.as_deref(),
            orig.is_subset,
            lines,
        ) {
            return reused;
        }
    }

    // Level 2: Resolve exact PDF embedded SFNT (even from subset if it covers all chars!) / System TrueType / Standard Type1 font.
    let resolved = match choice {
        FontChoice::Original(orig) => {
            if let Some(sfnt) = &orig.embedded_sfnt
                && sfnt_covers_lines(sfnt, lines)
            {
                let key = format!("pdf_sfnt:{}:{}", orig.clean_name(), needs_non_winansi);
                if let Some((rname, oid, use_hex, cid_map)) = created_cache.get(&key) {
                    return build_prepared_from_created(
                        rname.clone(),
                        *oid,
                        *use_hex,
                        cid_map.as_ref(),
                        lines,
                    );
                }
                if let Some(created) =
                    create_font_from_sfnt_bytes(doc, orig.clean_name(), sfnt, 0, false, lines, orig.is_bold, orig.is_italic, orig.is_serif, orig.is_monospace, needs_non_winansi)
                {
                    let res = build_prepared_from_created(
                        created.0.clone(),
                        created.1,
                        created.2,
                        created.3.as_ref(),
                        lines,
                    );
                    created_cache.insert(key, created);
                    return res;
                }
            }
            resolve_fallback_font_choice(orig)
        }
        other => other.clone(),
    };

    match &resolved {
        FontChoice::Standard(std_font) if !needs_non_winansi => {
            let key = format!("std:{}", String::from_utf8_lossy(std_font.pdf_base_font()));
            if let Some((rname, oid, use_hex, cid_map)) = created_cache.get(&key) {
                return build_prepared_from_created(
                    rname.clone(),
                    *oid,
                    *use_hex,
                    cid_map.as_ref(),
                    lines,
                );
            }
            let rname = std_font.pdf_resource_name().to_vec();
            let mut dict = Dictionary::new();
            dict.set("Type", Object::Name(b"Font".to_vec()));
            dict.set("Subtype", Object::Name(b"Type1".to_vec()));
            dict.set("BaseFont", Object::Name(std_font.pdf_base_font().to_vec()));
            dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
            let oid = doc.add_object(Object::Dictionary(dict));
            let entry = (rname.clone(), oid, false, None);
            created_cache.insert(key, entry);
            build_prepared_from_created(rname, oid, false, None, lines)
        }
        FontChoice::System {
            postscript_name,
            is_bold,
            is_italic,
            is_serif,
            is_monospace,
            ..
        } => {
            let key = format!("sys:{}:{needs_non_winansi}", normalize_font_key(postscript_name));
            if let Some((rname, oid, use_hex, cid_map)) = created_cache.get(&key) {
                return build_prepared_from_created(
                    rname.clone(),
                    *oid,
                    *use_hex,
                    cid_map.as_ref(),
                    lines,
                );
            }
            if let Some(loaded) = load_metrics_for_postscript(postscript_name)
                && !loaded.is_ttc
                && let Some(created) = create_font_from_sfnt_bytes(
                    doc,
                    postscript_name,
                    &loaded.bytes,
                    loaded.ttc_index,
                    loaded.is_ttc,
                    lines,
                    *is_bold,
                    *is_italic,
                    *is_serif,
                    *is_monospace,
                    needs_non_winansi,
                )
            {
                let res = build_prepared_from_created(
                    created.0.clone(),
                    created.1,
                    created.2,
                    created.3.as_ref(),
                    lines,
                );
                created_cache.insert(key, created);
                return res;
            }
            let std_f =
                StandardPdfFont::from_style(*is_monospace, *is_serif, *is_bold, *is_italic);
            create_or_reuse_standard_in_cache(doc, std_f, lines, created_cache)
        }
        _ => {
            // Standard font requested with non-WinAnsi glyphs (e.g. ✓ or α): upgrade to Arial or a covering system font as Type0!
            if needs_non_winansi {
                let candidate_ps = if load_metrics_for_postscript("ArialMT")
                    .is_some_and(|m| sfnt_covers_lines(&m.bytes, lines))
                {
                    Some("ArialMT".to_string())
                } else {
                    crate::fonts::system_font_index()
                        .iter()
                        .filter(|e| !e.is_ttc)
                        .find(|e| {
                            load_metrics_for_postscript(&e.postscript_name)
                                .is_some_and(|m| sfnt_covers_lines(&m.bytes, lines))
                        })
                        .map(|e| e.postscript_name.clone())
                };
                if let Some(ps) = candidate_ps
                    && let Some(loaded) = load_metrics_for_postscript(&ps)
                    && let Some(created) = create_font_from_sfnt_bytes(
                        doc,
                        &ps,
                        &loaded.bytes,
                        0,
                        false,
                        lines,
                        resolved.is_bold(),
                        resolved.is_italic(),
                        resolved.is_serif(),
                        resolved.is_monospace(),
                        true,
                    )
                {
                    return build_prepared_from_created(
                        created.0.clone(),
                        created.1,
                        created.2,
                        created.3.as_ref(),
                        lines,
                    );
                }
            }
            let std_f = match resolved {
                FontChoice::Standard(s) => s,
                _ => StandardPdfFont::from_style(
                    resolved.is_monospace(),
                    resolved.is_serif(),
                    resolved.is_bold(),
                    resolved.is_italic(),
                ),
            };
            create_or_reuse_standard_in_cache(doc, std_f, lines, created_cache)
        }
    }
}

fn create_or_reuse_standard_in_cache(
    doc: &mut Document,
    std_font: StandardPdfFont,
    lines: &[String],
    created_cache: &mut HashMap<String, (Vec<u8>, ObjectId, bool, Option<HashMap<char, u16>>)>,
) -> PreparedTextFont {
    let key = format!("std:{}", String::from_utf8_lossy(std_font.pdf_base_font()));
    if let Some((rname, oid, use_hex, cid_map)) = created_cache.get(&key) {
        return build_prepared_from_created(
            rname.clone(),
            *oid,
            *use_hex,
            cid_map.as_ref(),
            lines,
        );
    }
    let rname = std_font.pdf_resource_name().to_vec();
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Font".to_vec()));
    dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    dict.set("BaseFont", Object::Name(std_font.pdf_base_font().to_vec()));
    dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    let oid = doc.add_object(Object::Dictionary(dict));
    created_cache.insert(key, (rname.clone(), oid, false, None));
    build_prepared_from_created(rname, oid, false, None, lines)
}

fn build_prepared_from_created(
    resource_name: Vec<u8>,
    font_obj_id: ObjectId,
    use_hex: bool,
    cid_map: Option<&HashMap<char, u16>>,
    lines: &[String],
) -> PreparedTextFont {
    let encoded_lines = lines
        .iter()
        .map(|line| {
            if let Some(cmap) = cid_map {
                let mut bytes = Vec::with_capacity(line.chars().count() * 2);
                for ch in line.chars() {
                    let gid = cmap.get(&ch).copied().unwrap_or(0);
                    bytes.extend_from_slice(&gid.to_be_bytes());
                }
                (bytes, StringFormat::Hexadecimal)
            } else {
                let bytes = encode_winansi(line);
                let fmt = if use_hex {
                    StringFormat::Hexadecimal
                } else {
                    StringFormat::Literal
                };
                (bytes, fmt)
            }
        })
        .collect();

    PreparedTextFont {
        resource_name: resource_name.clone(),
        add_to_page_resources: Some((resource_name, font_obj_id)),
        encoded_lines,
    }
}

/// Try reusing the exact existing `/Font` object from the PDF without swapping fonts!
fn try_reuse_original_pdf_font(
    doc: &Document,
    page_id: ObjectId,
    font_oid: ObjectId,
    page_resource_name: Option<&[u8]>,
    is_subset: bool,
    lines: &[String],
) -> Option<PreparedTextFont> {
    let font_dict = doc.get_dictionary(font_oid).ok()?;
    let subtype = font_dict.get(b"Subtype").and_then(Object::as_name).ok()?;

    let mut encoded_lines = Vec::with_capacity(lines.len());

    if subtype == b"Type0" {
        // Type0 CID fonts: use ToUnicode CMap to check if all characters of the edited text exist in the subset/font.
        let tounicode_stream = font_dict
            .get_deref(b"ToUnicode", doc)
            .and_then(Object::as_stream)
            .ok()?;
        let decoded_cmap = tounicode_stream.decompressed_content().ok()?;
        encoded_lines = encode_lines_with_tounicode_bytes(&decoded_cmap, lines)?;
    } else if subtype == b"Type1" || subtype == b"TrueType" || subtype == b"MMType1" {
        if is_subset
            && let Ok(sfnt) = extract_fontfile2_bytes(font_dict, doc)
            && !sfnt_covers_lines(&sfnt, lines)
        {
            return None;
        }

        // Determine exact encoding of this PDF font (respecting WinAnsi, MacRoman, Differences, or StandardEncoding).
        let encoding = font_dict.get_font_encoding(doc).ok()?;

        // Never reuse SimpleEncoding("Identity-H") or unknown raw encodings as 1-byte.
        if matches!(encoding, Encoding::SimpleEncoding(n) if n != b"WinAnsiEncoding") {
            return None;
        }

        for line in lines {
            let encoded = encode_strict_with_lopdf(&encoding, line)?;
            encoded_lines.push((encoded, StringFormat::Literal));
        }
    } else {
        return None;
    }

    // Check if the page's /Resources/Font already points that exact resource_name to font_oid.
    let (resource_name, add_to_page_resources) = if let Some(rname) = page_resource_name
        && page_has_font_ref(doc, page_id, rname, font_oid)
    {
        (rname.to_vec(), None)
    } else {
        let rname = format!("F_ORIG_{}_{}", font_oid.0, font_oid.1).into_bytes();
        (rname.clone(), Some((rname, font_oid)))
    };

    Some(PreparedTextFont {
        resource_name,
        add_to_page_resources,
        encoded_lines,
    })
}

fn page_has_font_ref(doc: &Document, page_id: ObjectId, rname: &[u8], expected: ObjectId) -> bool {
    let Ok(page) = doc.get_dictionary(page_id) else {
        return false;
    };
    let Ok(res) = page.get_deref(b"Resources", doc).and_then(Object::as_dict) else {
        return false;
    };
    let Ok(fonts) = res.get_deref(b"Font", doc).and_then(Object::as_dict) else {
        return false;
    };
    fonts
        .get(rname)
        .and_then(Object::as_reference)
        .is_ok_and(|id| id == expected)
}

fn encode_strict_with_lopdf(encoding: &Encoding<'_>, text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for ch in text.chars() {
        let single = ch.to_string();
        let bytes = Document::encode_text(encoding, &single);
        if bytes.is_empty() {
            return None;
        }
        // Verify round-trip decoding matches the character so we never emit garbage glyphs!
        let decoded = Document::decode_text(encoding, &bytes).ok()?;
        if decoded != single {
            return None;
        }
        out.extend_from_slice(&bytes);
    }
    Some(out)
}

fn encode_lines_with_tounicode_bytes(
    bytes: &[u8],
    lines: &[String],
) -> Option<Vec<(Vec<u8>, StringFormat)>> {
    let mut tmp = Document::with_version("1.5");
    let stream_id = tmp.add_object(Object::Stream(Stream::new(Dictionary::new(), bytes.to_vec())));
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("ToUnicode", Object::Reference(stream_id));
    let font_id = tmp.add_object(Object::Dictionary(font));
    let fdict = tmp.get_dictionary(font_id).ok()?;
    let encoding = fdict.get_font_encoding(&tmp).ok()?;
    if !matches!(encoding, Encoding::UnicodeMapEncoding(_)) {
        return None;
    }
    let mut encoded_lines = Vec::with_capacity(lines.len());
    for line in lines {
        let encoded = encode_strict_with_lopdf(&encoding, line)?;
        encoded_lines.push((encoded, StringFormat::Hexadecimal));
    }
    Some(encoded_lines)
}

fn extract_fontfile2_bytes(font_dict: &Dictionary, doc: &Document) -> Result<Vec<u8>> {
    let fd = font_dict
        .get_deref(b"FontDescriptor", doc)
        .and_then(Object::as_dict)?;
    let stream = fd.get_deref(b"FontFile2", doc).and_then(Object::as_stream)?;
    Ok(stream.decompressed_content()?)
}

fn sfnt_covers_lines(sfnt_bytes: &[u8], lines: &[String]) -> bool {
    let Ok(font_ref) = skrifa::FontRef::from_index(sfnt_bytes, 0) else {
        return false;
    };
    let charmap = font_ref.charmap();
    for line in lines {
        for ch in line.chars() {
            let Some(gid) = charmap.map(ch) else {
                return false;
            };
            if gid.to_u32() == 0 && !ch.is_whitespace() {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn create_font_from_sfnt_bytes(
    doc: &mut Document,
    ps_name: &str,
    sfnt_bytes: &[u8],
    ttc_index: u32,
    is_ttc: bool,
    lines: &[String],
    is_bold: bool,
    is_italic: bool,
    is_serif: bool,
    is_monospace: bool,
    use_unicode_type0: bool,
) -> Option<(Vec<u8>, ObjectId, bool, Option<HashMap<char, u16>>)> {
    if is_ttc {
        return None;
    }
    let metrics = crate::fonts::parse_sfnt_metrics(sfnt_bytes.to_vec(), ttc_index, false)?;
    let font_ref = skrifa::FontRef::from_index(sfnt_bytes, 0).ok()?;

    let clean_ps: String = ps_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let base_font_name = if clean_ps.is_empty() {
        "EmbeddedFont".to_string()
    } else {
        clean_ps
    };

    let mut font_file_dict = Dictionary::new();
    font_file_dict.set("Length1", Object::Integer(sfnt_bytes.len() as i64));
    let mut font_stream = Stream::new(font_file_dict, sfnt_bytes.to_vec());
    let _ = font_stream.compress();
    let font_file_id = doc.add_object(Object::Stream(font_stream));

    let mut flags: i64 = if use_unicode_type0 { 4 } else { 32 };
    if is_monospace || metrics.is_monospace {
        flags |= 1;
    }
    if is_serif {
        flags |= 2;
    }
    if is_italic {
        flags |= 64;
    }

    let mut descriptor = Dictionary::new();
    descriptor.set("Type", Object::Name(b"FontDescriptor".to_vec()));
    descriptor.set("FontName", Object::Name(base_font_name.as_bytes().to_vec()));
    descriptor.set("Flags", Object::Integer(flags));
    descriptor.set(
        "FontBBox",
        metrics
            .bbox
            .iter()
            .map(|&v| Object::Integer(i64::from(v)))
            .collect::<Vec<_>>(),
    );
    descriptor.set("ItalicAngle", Object::Real(metrics.italic_angle));
    descriptor.set("Ascent", Object::Integer(i64::from(metrics.ascent)));
    descriptor.set("Descent", Object::Integer(i64::from(metrics.descent)));
    descriptor.set("CapHeight", Object::Integer(i64::from(metrics.cap_height)));
    descriptor.set("StemV", Object::Integer(if is_bold { 130 } else { 80 }));
    descriptor.set("FontFile2", Object::Reference(font_file_id));
    let descriptor_id = doc.add_object(Object::Dictionary(descriptor));

    let rname = format!("F_ED_{}", font_file_id.0).into_bytes();

    if !use_unicode_type0 {
        let widths: Vec<Object> = metrics
            .winansi_widths
            .iter()
            .map(|&w| Object::Integer(i64::from(w)))
            .collect();

        let mut font_dict = Dictionary::new();
        font_dict.set("Type", Object::Name(b"Font".to_vec()));
        font_dict.set("Subtype", Object::Name(b"TrueType".to_vec()));
        font_dict.set("BaseFont", Object::Name(base_font_name.as_bytes().to_vec()));
        font_dict.set("FirstChar", Object::Integer(32));
        font_dict.set("LastChar", Object::Integer(255));
        font_dict.set("Widths", Object::Array(widths));
        font_dict.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        font_dict.set("FontDescriptor", Object::Reference(descriptor_id));
        let oid = doc.add_object(Object::Dictionary(font_dict));
        return Some((rname, oid, false, None));
    }

    // Unicode Type0 + CIDFontType2 + Identity-H + ToUnicode for full Unicode (✓, α, €, etc.).
    let charmap = font_ref.charmap();
    let glyph_metrics = font_ref.glyph_metrics(
        skrifa::instance::Size::new(1000.0),
        skrifa::instance::LocationRef::default(),
    );

    let mut char_to_gid: HashMap<char, u16> = HashMap::new();
    let mut gid_entries: BTreeMap<u16, (i32, char)> = BTreeMap::new();
    for line in lines {
        for ch in line.chars() {
            if let Some(gid) = charmap.map(ch) {
                let g = gid.to_u32() as u16;
                if g != 0 {
                    char_to_gid.insert(ch, g);
                    let w = glyph_metrics.advance_width(gid).unwrap_or(500.0).round() as i32;
                    gid_entries.entry(g).or_insert((w, ch));
                }
            }
        }
    }

    let mut w_array: Vec<Object> = Vec::new();
    for (&gid, &(w, _)) in &gid_entries {
        w_array.push(Object::Integer(i64::from(gid)));
        w_array.push(Object::Array(vec![Object::Integer(i64::from(w))]));
    }

    let mut cid_sys_info = Dictionary::new();
    cid_sys_info.set("Registry", text_string("Adobe"));
    cid_sys_info.set("Ordering", text_string("Identity"));
    cid_sys_info.set("Supplement", Object::Integer(0));

    let mut cid_font = Dictionary::new();
    cid_font.set("Type", Object::Name(b"Font".to_vec()));
    cid_font.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
    cid_font.set("BaseFont", Object::Name(base_font_name.as_bytes().to_vec()));
    cid_font.set("CIDSystemInfo", Object::Dictionary(cid_sys_info));
    cid_font.set("FontDescriptor", Object::Reference(descriptor_id));
    cid_font.set("DW", Object::Integer(500));
    cid_font.set("W", Object::Array(w_array));
    cid_font.set("CIDToGIDMap", Object::Name(b"Identity".to_vec()));
    let cid_font_id = doc.add_object(Object::Dictionary(cid_font));

    let mut tounicode = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let pairs: Vec<(u16, char)> = gid_entries.iter().map(|(&g, &(_, ch))| (g, ch)).collect();
    for chunk in pairs.chunks(100) {
        tounicode.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for &(gid, ch) in chunk {
            let mut utf16 = [0u16; 2];
            let units = ch.encode_utf16(&mut utf16);
            let hex: String = units.iter().map(|u| format!("{u:04X}")).collect();
            tounicode.push_str(&format!("<{gid:04X}> <{hex}>\n"));
        }
        tounicode.push_str("endbfchar\n");
    }
    tounicode.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let mut cmap_stream = Stream::new(Dictionary::new(), tounicode.into_bytes());
    let _ = cmap_stream.compress();
    let cmap_id = doc.add_object(Object::Stream(cmap_stream));

    let mut type0 = Dictionary::new();
    type0.set("Type", Object::Name(b"Font".to_vec()));
    type0.set("Subtype", Object::Name(b"Type0".to_vec()));
    type0.set("BaseFont", Object::Name(base_font_name.as_bytes().to_vec()));
    type0.set("Encoding", Object::Name(b"Identity-H".to_vec()));
    type0.set("DescendantFonts", vec![Object::Reference(cid_font_id)]);
    type0.set("ToUnicode", Object::Reference(cmap_id));
    let oid = doc.add_object(Object::Dictionary(type0));

    Some((rname, oid, true, Some(char_to_gid)))
}

fn ensure_page_resources(
    doc: &mut Document,
    page_id: ObjectId,
    font_ids: &[(Vec<u8>, ObjectId)],
    gs_ids: &[(Vec<u8>, ObjectId)],
) -> Result<()> {
    let mut resources_dict = match doc.get_dictionary(page_id)?.get(b"Resources") {
        Ok(Object::Reference(res_id)) => doc.get_dictionary(*res_id).cloned().unwrap_or_default(),
        Ok(Object::Dictionary(d)) => d.clone(),
        _ => resolve_inherited_dict(page_id, b"Resources", doc).unwrap_or_default(),
    };

    if !font_ids.is_empty() {
        let mut font_dict = match resources_dict.get(b"Font") {
            Ok(Object::Reference(f_id)) => doc.get_dictionary(*f_id).cloned().unwrap_or_default(),
            Ok(Object::Dictionary(d)) => d.clone(),
            _ => Dictionary::new(),
        };

        for (rname, font_id) in font_ids {
            font_dict.set(rname.as_slice(), Object::Reference(*font_id));
        }
        resources_dict.set("Font", Object::Dictionary(font_dict));
    }

    if !gs_ids.is_empty() {
        let mut gs_dict = match resources_dict.get(b"ExtGState") {
            Ok(Object::Reference(g_id)) => doc.get_dictionary(*g_id).cloned().unwrap_or_default(),
            Ok(Object::Dictionary(d)) => d.clone(),
            _ => Dictionary::new(),
        };

        for (gname, gs_id) in gs_ids {
            gs_dict.set(gname.as_slice(), Object::Reference(*gs_id));
        }
        resources_dict.set("ExtGState", Object::Dictionary(gs_dict));
    }

    let page_dict = doc.get_object_mut(page_id).and_then(Object::as_dict_mut)?;
    page_dict.set("Resources", Object::Dictionary(resources_dict));
    Ok(())
}

fn wrap_existing_page_state(doc: &mut Document, page_id: ObjectId) -> Result<()> {
    let existing = doc.get_page_contents(page_id);
    if existing.is_empty() {
        return Ok(());
    }

    let raw_content = doc.get_page_content(page_id);
    if let Ok(decoded) = Content::decode(&raw_content) {
        let mut depth: i32 = 0;
        for op in &decoded.operations {
            match op.operator.as_str() {
                "q" => depth += 1,
                "Q" => depth = (depth - 1).max(0),
                _ => {}
            }
        }
        if depth > 0 {
            let mut close = Vec::new();
            for _ in 0..depth {
                close.extend_from_slice(b"Q\n");
            }
            doc.add_page_contents(page_id, close)?;
            return Ok(());
        }
    }

    let q_id = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), b"q\n".to_vec())));
    let big_q_id = doc.add_object(Object::Stream(Stream::new(
        Dictionary::new(),
        b"\nQ\n".to_vec(),
    )));

    let mut list = Vec::with_capacity(existing.len() + 2);
    list.push(Object::Reference(q_id));
    for id in existing {
        list.push(Object::Reference(id));
    }
    list.push(Object::Reference(big_q_id));

    let page_mut = doc.get_object_mut(page_id).and_then(Object::as_dict_mut)?;
    page_mut.set("Contents", list);
    Ok(())
}

fn encode_winansi(text: &str) -> Vec<u8> {
    Document::encode_text(&Encoding::SimpleEncoding(b"WinAnsiEncoding"), text)
}

fn read_rect(dict: &Dictionary, doc: &Document) -> Option<[f32; 4]> {
    let arr = dict.get_deref(b"Rect", doc).ok()?.as_array().ok()?;
    if arr.len() < 4 {
        return None;
    }
    let f = |o: &Object| -> Option<f32> {
        match o {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(r) => Some(*r),
            _ => None,
        }
    };
    Some([f(&arr[0])?, f(&arr[1])?, f(&arr[2])?, f(&arr[3])?])
}

fn pdf_rect_to_visual(rect: [f32; 4], pdf_to_visual: Affine) -> [f32; 4] {
    let p0 = pdf_to_visual * Point::new(f64::from(rect[0]), f64::from(rect[1]));
    let p1 = pdf_to_visual * Point::new(f64::from(rect[2]), f64::from(rect[3]));
    let min_x = p0.x.min(p1.x) as f32;
    let min_y = p0.y.min(p1.y) as f32;
    let max_x = p0.x.max(p1.x) as f32;
    let max_y = p0.y.max(p1.y) as f32;
    [
        min_x,
        min_y,
        (max_x - min_x).max(4.0),
        (max_y - min_y).max(4.0),
    ]
}

fn extract_acroform_default_da(doc: &Document) -> Option<String> {
    let cat = doc.catalog().ok()?;
    let af = cat.get_deref(b"AcroForm", doc).ok()?.as_dict().ok()?;
    let da = af.get_deref(b"DA", doc).ok()?;
    decode_text_string(da).ok()
}

fn resolve_inherited_name(start_id: ObjectId, key: &[u8], doc: &Document) -> Option<Vec<u8>> {
    let mut curr = Some(start_id);
    for _ in 0..16 {
        let id = curr?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(obj) = dict.get_deref(key, doc)
            && let Ok(name) = obj.as_name()
        {
            return Some(name.to_vec());
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    None
}

fn resolve_inherited_name_string(start_id: ObjectId, key: &[u8], doc: &Document) -> Option<String> {
    resolve_inherited_name(start_id, key, doc).map(|n| String::from_utf8_lossy(&n).to_string())
}

fn resolve_inherited_int(start_id: ObjectId, key: &[u8], doc: &Document) -> Option<i64> {
    let mut curr = Some(start_id);
    for _ in 0..16 {
        let id = curr?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(obj) = dict.get_deref(key, doc)
            && let Ok(v) = obj.as_i64()
        {
            return Some(v);
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    None
}

fn resolve_inherited_text(start_id: ObjectId, key: &[u8], doc: &Document) -> Option<String> {
    let mut curr = Some(start_id);
    for _ in 0..16 {
        let id = curr?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(obj) = dict.get_deref(key, doc)
            && let Ok(s) = decode_text_string(obj)
        {
            return Some(s);
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    None
}

fn resolve_inherited_dict(start_id: ObjectId, key: &[u8], doc: &Document) -> Option<Dictionary> {
    let mut curr = doc
        .get_dictionary(start_id)
        .ok()?
        .get(b"Parent")
        .and_then(Object::as_reference)
        .ok();
    for _ in 0..16 {
        let id = curr?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(obj) = dict.get_deref(key, doc)
            && let Ok(d) = obj.as_dict()
        {
            return Some(d.clone());
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    None
}

fn build_field_name(start_id: ObjectId, doc: &Document) -> String {
    let mut parts = Vec::new();
    let mut curr = Some(start_id);
    for _ in 0..16 {
        let Some(id) = curr else { break };
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(obj) = dict.get_deref(b"T", doc)
            && let Ok(part) = decode_text_string(obj)
            && !part.is_empty()
        {
            parts.push(part);
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    parts.reverse();
    parts.join(".")
}

fn parse_da_font_size(da: &str) -> Option<f32> {
    let tokens: Vec<&str> = da.split_whitespace().collect();
    for i in 1..tokens.len() {
        if tokens[i] == "Tf"
            && let Ok(size) = tokens[i - 1].parse::<f32>()
            && size > 0.0
        {
            return Some(size);
        }
    }
    None
}

fn detect_checkbox_export_value(widget: &Dictionary, doc: &Document) -> String {
    if let Ok(ap) = widget.get_deref(b"AP", doc).and_then(Object::as_dict)
        && let Ok(n) = ap.get_deref(b"N", doc).and_then(Object::as_dict)
    {
        for (k, _) in n.iter() {
            if k != b"Off" {
                return String::from_utf8_lossy(k).to_string();
            }
        }
    }
    "Yes".to_string()
}

fn extract_choice_options(start_id: ObjectId, doc: &Document) -> Vec<String> {
    let mut curr = Some(start_id);
    for _ in 0..16 {
        let Some(id) = curr else { break };
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(arr) = dict.get_deref(b"Opt", doc).and_then(Object::as_array) {
            return arr
                .iter()
                .filter_map(|item| match item {
                    Object::Array(pair) => pair.last().and_then(|o| decode_text_string(o).ok()),
                    other => decode_text_string(other).ok(),
                })
                .collect();
        }
        curr = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    Vec::new()
}

/// Create a minimal valid blank or sample PDF for testing or quick verification.
#[allow(dead_code)]
pub fn create_sample_pdf(path: &Path) -> Result<()> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica-Oblique".to_vec()));
    font.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    let font_id = doc.add_object(font);

    let mut fonts = Dictionary::new();
    fonts.set("F1", font_id);
    let mut resources = Dictionary::new();
    resources.set("Font", fonts);

    let ops = vec![
        Operation::new("BT", vec![]),
        Operation::new(
            "Tf",
            vec![Object::Name(b"F1".to_vec()), Object::Integer(14)],
        ),
        Operation::new("Td", vec![Object::Integer(60), Object::Integer(730)]),
        Operation::new(
            "Tj",
            vec![Object::String(b"M3".to_vec(), StringFormat::Literal)],
        ),
        Operation::new("Td", vec![Object::Integer(220), Object::Integer(0)]),
        Operation::new(
            "Tj",
            vec![Object::String(b"26 / 25".to_vec(), StringFormat::Literal)],
        ),
        Operation::new("ET", vec![]),
    ];
    let content = Content { operations: ops };
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.encode()?));

    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", pages_id);
    page.set(
        "MediaBox",
        vec![0.into(), 0.into(), 595.into(), 842.into()],
    );
    page.set("Resources", resources);
    page.set("Contents", content_id);
    let page_id = doc.add_object(page);

    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Kids", vec![page_id.into()]);
    pages.set("Count", 1);
    doc.objects.insert(pages_id, Object::Dictionary(pages));

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", pages_id);
    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", catalog_id);

    doc.save(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::load_metrics_for_postscript;
    use crate::model::OriginalPdfFontRef;
    use crate::pdf_render::PdfRenderer;

    fn build_multi_font_test_pdf() -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        // 1. Standard Type1 Helvetica-Oblique
        let mut f_helv_obl = Dictionary::new();
        f_helv_obl.set("Type", Object::Name(b"Font".to_vec()));
        f_helv_obl.set("Subtype", Object::Name(b"Type1".to_vec()));
        f_helv_obl.set("BaseFont", Object::Name(b"Helvetica-Oblique".to_vec()));
        f_helv_obl.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        let f1_id = doc.add_object(f_helv_obl);

        // 2. Standard Type1 Times-BoldItalic
        let mut f_times_bi = Dictionary::new();
        f_times_bi.set("Type", Object::Name(b"Font".to_vec()));
        f_times_bi.set("Subtype", Object::Name(b"Type1".to_vec()));
        f_times_bi.set("BaseFont", Object::Name(b"Times-BoldItalic".to_vec()));
        f_times_bi.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        let f2_id = doc.add_object(f_times_bi);

        // 3. Non-embedded TrueType Arial,Italic
        let mut f_arial_i = Dictionary::new();
        f_arial_i.set("Type", Object::Name(b"Font".to_vec()));
        f_arial_i.set("Subtype", Object::Name(b"TrueType".to_vec()));
        f_arial_i.set("BaseFont", Object::Name(b"Arial,Italic".to_vec()));
        f_arial_i.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        let f3_id = doc.add_object(f_arial_i);

        // 4. Embedded TrueType Georgia-Italic (if present on Windows, else Type1 Courier-Bold)
        let f4_id = if let Some(georgia) = load_metrics_for_postscript("Georgia-Italic") {
            let mut ff_dict = Dictionary::new();
            ff_dict.set("Length1", Object::Integer(georgia.bytes.len() as i64));
            let ff_id = doc.add_object(Object::Stream(Stream::new(
                ff_dict,
                georgia.bytes.as_ref().clone(),
            )));
            let mut desc = Dictionary::new();
            desc.set("Type", Object::Name(b"FontDescriptor".to_vec()));
            desc.set("FontName", Object::Name(b"ABCDEE+Georgia-Italic".to_vec()));
            desc.set("Flags", Object::Integer(98)); // Serif + Nonsymbolic + Italic
            desc.set("FontBBox", vec![(-200).into(), (-250).into(), 1100.into(), 950.into()]);
            desc.set("ItalicAngle", Object::Real(-12.0));
            desc.set("Ascent", Object::Integer(georgia.ascent as i64));
            desc.set("Descent", Object::Integer(georgia.descent as i64));
            desc.set("CapHeight", Object::Integer(georgia.cap_height as i64));
            desc.set("StemV", Object::Integer(80));
            desc.set("FontFile2", Object::Reference(ff_id));
            let desc_id = doc.add_object(desc);
            let widths: Vec<Object> = georgia
                .winansi_widths
                .iter()
                .map(|&w| Object::Integer(i64::from(w)))
                .collect();
            let mut f = Dictionary::new();
            f.set("Type", Object::Name(b"Font".to_vec()));
            f.set("Subtype", Object::Name(b"TrueType".to_vec()));
            f.set("BaseFont", Object::Name(b"ABCDEE+Georgia-Italic".to_vec()));
            f.set("FirstChar", Object::Integer(32));
            f.set("LastChar", Object::Integer(255));
            f.set("Widths", widths);
            f.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
            f.set("FontDescriptor", Object::Reference(desc_id));
            doc.add_object(f)
        } else {
            let mut f = Dictionary::new();
            f.set("Type", Object::Name(b"Font".to_vec()));
            f.set("Subtype", Object::Name(b"Type1".to_vec()));
            f.set("BaseFont", Object::Name(b"Courier-Bold".to_vec()));
            f.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
            doc.add_object(f)
        };

        // 5. Text with 0.72 opacity via ExtGState (/ca 0.72) and RGB dark-gray/blue color.
        let mut gs72 = Dictionary::new();
        gs72.set("Type", Object::Name(b"ExtGState".to_vec()));
        gs72.set("ca", Object::Real(0.72));
        gs72.set("CA", Object::Real(0.72));
        let gs72_id = doc.add_object(gs72);
        let mut ext_gs = Dictionary::new();
        ext_gs.set("GS72", gs72_id);

        let mut fonts = Dictionary::new();
        fonts.set("F1", f1_id);
        fonts.set("F2", f2_id);
        fonts.set("F3", f3_id);
        fonts.set("F4", f4_id);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts.clone());
        resources.set("ExtGState", ext_gs);

        let ops = vec![
            // Draw tight table cell borders around M3 (2pt above/below/left) to verify border antialiasing doesn't turn bg gray.
            Operation::new("q", vec![]),
            Operation::new("w", vec![Object::Real(0.8)]),
            Operation::new("G", vec![Object::Real(0.0)]),
            Operation::new("re", vec![Object::Integer(55), Object::Integer(745), Object::Integer(180), Object::Integer(18)]),
            Operation::new("S", vec![]),
            Operation::new("Q", vec![]),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(12)]),
            Operation::new("gs", vec![Object::Name(b"GS72".to_vec())]),
            Operation::new("rg", vec![Object::Real(0.2), Object::Real(0.25), Object::Real(0.35)]),
            Operation::new("Td", vec![Object::Integer(60), Object::Integer(750)]),
            Operation::new("Tj", vec![Object::String(b"M3".to_vec(), StringFormat::Literal)]),
            Operation::new("Td", vec![Object::Integer(200), Object::Integer(0)]),
            Operation::new("Tj", vec![Object::String(b"26 / 25".to_vec(), StringFormat::Literal)]),
            Operation::new("ET", vec![]),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F2".to_vec()), Object::Integer(14)]),
            Operation::new("g", vec![Object::Real(0.0)]),
            Operation::new("Td", vec![Object::Integer(60), Object::Integer(710)]),
            Operation::new("Tj", vec![Object::String(b"Titulo Serif".to_vec(), StringFormat::Literal)]),
            Operation::new("ET", vec![]),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F3".to_vec()), Object::Integer(11)]),
            Operation::new("Td", vec![Object::Integer(60), Object::Integer(670)]),
            Operation::new("Tj", vec![Object::String(b"Dato Arial".to_vec(), StringFormat::Literal)]),
            Operation::new("ET", vec![]),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F4".to_vec()), Object::Integer(13)]),
            Operation::new("Td", vec![Object::Integer(60), Object::Integer(630)]),
            Operation::new("Tj", vec![Object::String(b"Nota Georgia".to_vec(), StringFormat::Literal)]),
            Operation::new("ET", vec![]),
        ];
        let content_id = doc.add_object(Stream::new(
            Dictionary::new(),
            Content { operations: ops }.encode().unwrap(),
        ));

        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", pages_id);
        page.set("MediaBox", vec![0.into(), 0.into(), 595.into(), 842.into()]);
        page.set("Resources", resources.clone());
        page.set("Contents", content_id);
        let page_id = doc.add_object(page);

        let mut text_widget = Dictionary::new();
        text_widget.set("Type", Object::Name(b"Annot".to_vec()));
        text_widget.set("Subtype", Object::Name(b"Widget".to_vec()));
        text_widget.set("FT", Object::Name(b"Tx".to_vec()));
        text_widget.set("T", text_string("nombre"));
        text_widget.set("V", text_string("Inicial"));
        text_widget.set("DA", text_string("/F2 14 Tf 0.8 0.1 0.1 rg"));
        text_widget.set("Rect", vec![50.into(), 540.into(), 250.into(), 568.into()]);
        text_widget.set("P", page_id);
        let text_widget_id = doc.add_object(text_widget);

        let mut chk_widget = Dictionary::new();
        chk_widget.set("Type", Object::Name(b"Annot".to_vec()));
        chk_widget.set("Subtype", Object::Name(b"Widget".to_vec()));
        chk_widget.set("FT", Object::Name(b"Btn".to_vec()));
        chk_widget.set("T", text_string("aceptado"));
        chk_widget.set("V", Object::Name(b"Off".to_vec()));
        chk_widget.set("AS", Object::Name(b"Off".to_vec()));
        chk_widget.set("Rect", vec![50.into(), 500.into(), 66.into(), 516.into()]);
        chk_widget.set("P", page_id);
        let chk_widget_id = doc.add_object(chk_widget);

        doc.get_object_mut(page_id)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![text_widget_id.into(), chk_widget_id.into()]);

        let mut acroform = Dictionary::new();
        acroform.set("Fields", vec![text_widget_id.into(), chk_widget_id.into()]);
        acroform.set("DR", resources);

        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(b"Pages".to_vec()));
        pages.set("Kids", vec![page_id.into()]);
        pages.set("Count", 1);
        doc.objects.insert(pages_id, Object::Dictionary(pages));

        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", pages_id);
        catalog.set("AcroForm", acroform);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        buf
    }

    fn orig_base_font(choice: &FontChoice) -> &str {
        match choice {
            FontChoice::Original(o) => &o.base_font,
            _ => "",
        }
    }

    #[test]
    fn preserves_exact_pdf_fonts_on_edit_and_roundtrip() {
        let initial_bytes = build_multi_font_test_pdf();
        let renderer = PdfRenderer::from_bytes(initial_bytes.clone()).unwrap();
        let transforms = vec![renderer.pdf_to_visual_transform(0).unwrap()];

        let lines = renderer.extract_text_lines(0);
        let m3 = lines.iter().find(|l| l.text == "M3").expect("M3");
        let seats = lines.iter().find(|l| l.text == "26 / 25").expect("26 / 25");
        let serif = lines.iter().find(|l| l.text == "Titulo Serif").expect("Titulo Serif");
        let arial_i = lines.iter().find(|l| l.text == "Dato Arial").expect("Dato Arial");
        let georgia = lines.iter().find(|l| l.text == "Nota Georgia").expect("Nota Georgia");

        // Verify ALL 4 distinct original PDF fonts were detected WITHOUT changing any of them!
        assert_eq!(orig_base_font(&m3.detected_font), "Helvetica-Oblique");
        assert!(m3.detected_font.is_italic());
        assert_eq!(orig_base_font(&serif.detected_font), "Times-BoldItalic");
        assert!(serif.detected_font.is_bold() && serif.detected_font.is_italic());
        assert_eq!(orig_base_font(&arial_i.detected_font), "Arial,Italic");
        assert!(arial_i.detected_font.is_italic());
        assert!(orig_base_font(&georgia.detected_font).contains("Georgia-Italic") || orig_base_font(&georgia.detected_font) == "Courier-Bold");

        // Verify RGB color, 0.72 opacity, AND pure white bg (not gray from table borders!) on M3!
        assert_eq!(m3.detected_color, [51, 64, 89]);
        assert_eq!(m3.detected_bg_color, [255, 255, 255]);
        assert!((m3.detected_alpha - 0.72).abs() < 0.03, "got alpha {}", m3.detected_alpha);

        let mut fields = extract_form_fields(&initial_bytes, &transforms).unwrap();
        fields[0].value = "María Ñoño".to_string();
        fields[1].toggle_checkbox();

        // Edit M3 -> M3 - C3, Titulo Serif -> Titulo Nuevo, Dato Arial -> Dato Español, Nota Georgia -> Nota Nueva ✓
        let overlays = vec![
            OverlayItem {
                id: 1,
                page_index: 0,
                kind: OverlayKind::TextBox,
                x: m3.visual_rect[0],
                y: m3.visual_rect[1],
                width: 140.0,
                height: m3.visual_rect[3],
                text: "M3 - C3".to_string(),
                font: m3.detected_font.clone(),
                font_size: m3.estimated_font_size,
                horiz_scale: m3.horiz_scale,
                text_color: m3.detected_color,
                text_alpha: m3.detected_alpha,
                cover_mode: CoverMode::OriginalTextOnly(m3.visual_rect),
                bg_color: m3.detected_bg_color,
                align: TextAlign::Left,
                exact_baseline: true,
            },
            OverlayItem {
                id: 2,
                page_index: 0,
                kind: OverlayKind::TextBox,
                x: serif.visual_rect[0],
                y: serif.visual_rect[1],
                width: 200.0,
                height: serif.visual_rect[3],
                text: "Titulo Nuevo".to_string(),
                font: serif.detected_font.clone(),
                font_size: serif.estimated_font_size,
                horiz_scale: serif.horiz_scale,
                text_color: serif.detected_color,
                text_alpha: serif.detected_alpha,
                cover_mode: CoverMode::OriginalTextOnly(serif.visual_rect),
                bg_color: serif.detected_bg_color,
                align: TextAlign::Left,
                exact_baseline: true,
            },
            OverlayItem {
                id: 3,
                page_index: 0,
                kind: OverlayKind::TextBox,
                x: arial_i.visual_rect[0],
                y: arial_i.visual_rect[1],
                width: 200.0,
                height: arial_i.visual_rect[3],
                text: "Dato Español".to_string(),
                font: arial_i.detected_font.clone(),
                font_size: arial_i.estimated_font_size,
                horiz_scale: arial_i.horiz_scale,
                text_color: arial_i.detected_color,
                text_alpha: arial_i.detected_alpha,
                cover_mode: CoverMode::OriginalTextOnly(arial_i.visual_rect),
                bg_color: arial_i.detected_bg_color,
                align: TextAlign::Left,
                exact_baseline: true,
            },
            OverlayItem {
                id: 4,
                page_index: 0,
                kind: OverlayKind::TextBox,
                x: georgia.visual_rect[0],
                y: georgia.visual_rect[1],
                width: 220.0,
                height: georgia.visual_rect[3],
                text: "Nota Nueva".to_string(),
                font: georgia.detected_font.clone(),
                font_size: georgia.estimated_font_size,
                horiz_scale: georgia.horiz_scale,
                text_color: georgia.detected_color,
                text_alpha: georgia.detected_alpha,
                cover_mode: CoverMode::OriginalTextOnly(georgia.visual_rect),
                bg_color: georgia.detected_bg_color,
                align: TextAlign::Left,
                exact_baseline: true,
            },
        ];

        let edited_bytes =
            apply_edits_to_bytes(&initial_bytes, &fields, &overlays, &transforms).unwrap();
        let reloaded = PdfRenderer::from_bytes(edited_bytes.clone()).unwrap();
        let rendered = reloaded.render_page(0, 1.0).unwrap();
        assert_eq!(rendered.rgba.len(), rendered.width * rendered.height * 4);

        let reloaded_lines = reloaded.extract_text_lines(0);
        let r_m3 = reloaded_lines.iter().find(|l| l.text == "M3 - C3").expect("M3 - C3");
        let r_serif = reloaded_lines.iter().find(|l| l.text == "Titulo Nuevo").expect("Titulo Nuevo");
        let r_arial = reloaded_lines.iter().find(|l| l.text == "Dato Español").expect("Dato Español");
        let r_georgia = reloaded_lines.iter().find(|l| l.text == "Nota Nueva").expect("Nota Nueva");
        let r_seats = reloaded_lines.iter().find(|l| l.text == "26 / 25").expect("26 / 25");

        // Exact same BaseFont, color, AND opacity preserved in the saved PDF!
        assert_eq!(orig_base_font(&r_m3.detected_font), "Helvetica-Oblique");
        assert_eq!(r_m3.detected_color, [51, 64, 89]);
        assert!((r_m3.detected_alpha - 0.72).abs() < 0.03, "reloaded alpha {}", r_m3.detected_alpha);
        assert_eq!(orig_base_font(&r_serif.detected_font), "Times-BoldItalic");
        assert_eq!(orig_base_font(&r_arial.detected_font), "Arial,Italic");
        assert!(orig_base_font(&r_georgia.detected_font).contains("Georgia-Italic") || orig_base_font(&r_georgia.detected_font) == "Courier-Bold");

        // Neighboring column did not move!
        assert!((r_seats.visual_rect[0] - seats.visual_rect[0]).abs() < 1.0);

        // Verify AcroForm /AP -> /N kept /F2 (Times-BoldItalic) and color 0.8 0.1 0.1 rg!
        let doc = Document::load_mem(&edited_bytes).unwrap();
        let wid = doc.get_dictionary(fields[0].id).unwrap();
        let ap = wid.get_deref(b"AP", &doc).unwrap().as_dict().unwrap();
        let n_stream = ap.get_deref(b"N", &doc).unwrap().as_stream().unwrap();
        let n_content = String::from_utf8_lossy(&n_stream.decompressed_content().unwrap()).to_string();
        assert!(
            n_content.contains("/F2 14.0 Tf") || n_content.contains("/F2 14 Tf"),
            "AcroForm AP did not keep /F2 14 Tf: {n_content}"
        );
        assert!(n_content.contains("0.8 0.1 0.1 rg"), "AcroForm AP did not keep color: {n_content}");
    }

    #[test]
    fn rotated_page_and_fill_stroke_and_unicode_type0_roundtrip() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let mut f = Dictionary::new();
        f.set("Type", Object::Name(b"Font".to_vec()));
        f.set("Subtype", Object::Name(b"Type1".to_vec()));
        f.set("BaseFont", Object::Name(b"Courier-Bold".to_vec()));
        f.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        let f_id = doc.add_object(f);

        let mut fonts = Dictionary::new();
        fonts.set("F1", f_id);
        let mut resources = Dictionary::new();
        resources.set("Font", fonts);

        // Include 2 Tr (FillAndStroke) on a 90-deg rotated page.
        let ops = vec![
            // Draw tight table cell borders around M3 (2pt above/below/left) to verify border antialiasing doesn't turn bg gray.
            Operation::new("q", vec![]),
            Operation::new("w", vec![Object::Real(0.8)]),
            Operation::new("G", vec![Object::Real(0.0)]),
            Operation::new("re", vec![Object::Integer(55), Object::Integer(745), Object::Integer(180), Object::Integer(18)]),
            Operation::new("S", vec![]),
            Operation::new("Q", vec![]),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(12)]),
            Operation::new("Tr", vec![Object::Integer(2)]),
            Operation::new("Td", vec![Object::Integer(100), Object::Integer(700)]),
            Operation::new("Tj", vec![Object::String(b"Rotated Line".to_vec(), StringFormat::Literal)]),
            Operation::new("ET", vec![]),
        ];
        let content_id = doc.add_object(Stream::new(
            Dictionary::new(),
            Content { operations: ops }.encode().unwrap(),
        ));

        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", pages_id);
        page.set("MediaBox", vec![0.into(), 0.into(), 595.into(), 842.into()]);
        page.set("Rotate", Object::Integer(90));
        page.set("Resources", resources);
        page.set("Contents", content_id);
        let page_id = doc.add_object(page);

        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(b"Pages".to_vec()));
        pages.set("Kids", vec![page_id.into()]);
        pages.set("Count", 1);
        doc.objects.insert(pages_id, Object::Dictionary(pages));

        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", pages_id);
        let catalog_id = doc.add_object(catalog);
        doc.trailer.set("Root", catalog_id);

        let mut initial = Vec::new();
        doc.save_to(&mut initial).unwrap();

        let renderer = PdfRenderer::from_bytes(initial.clone()).unwrap();
        let transforms = vec![renderer.pdf_to_visual_transform(0).unwrap()];
        let lines = renderer.extract_text_lines(0);

        // Must group into 1 single non-duplicated line despite /Rotate 90 and 2 Tr!
        assert_eq!(lines.len(), 1, "expected 1 line, got: {lines:?}");
        assert_eq!(lines[0].text, "Rotated Line");
        assert_eq!(orig_base_font(&lines[0].detected_font), "Courier-Bold");

        // Also verify non-WinAnsi Unicode (✓) doesn't get dropped when saving an overlay.
        let overlays = vec![OverlayItem {
            id: 1,
            page_index: 0,
            kind: OverlayKind::TextBox,
            x: 80.0,
            y: 80.0,
            width: 180.0,
            height: 24.0,
            text: "Aprobado α ≥".to_string(),
            font: FontChoice::Standard(StandardPdfFont::HelveticaBold),
            font_size: 12.0,
            horiz_scale: 1.0,
            text_color: [0, 0, 0],
            text_alpha: 1.0,
            cover_mode: CoverMode::FullBox,
            bg_color: [255, 255, 255],
            align: TextAlign::Left,
            exact_baseline: false,
        }];
        let saved = apply_edits_to_bytes(&initial, &[], &overlays, &transforms).unwrap();
        let reloaded = PdfRenderer::from_bytes(saved).unwrap();
        let rlines = reloaded.extract_text_lines(0);
        assert!(
            rlines.iter().any(|l| l.text.contains("Aprobado α ≥")),
            "expected Unicode glyphs preserved in saved PDF, got: {rlines:?}"
        );
    }

    #[test]
    fn keeps_subset_font_or_resolves_system_match_on_new_chars() {
        // Test with OriginalPdfFontRef when is_subset=true and new chars force fallback resolution
        let orig = OriginalPdfFontRef {
            page_index: 0,
            font_obj_id: None,
            resource_name: None,
            base_font: "ABCDEE+Calibri-BoldItalic".to_string(),
            subtype: "Type0".to_string(),
            is_subset: true,
            is_bold: true,
            is_italic: true,
            is_serif: false,
            is_monospace: false,
            ascent_ratio: 0.88,
            embedded_sfnt: None,
        };
        let resolved = resolve_fallback_font_choice(&orig);
        assert!(resolved.is_bold() && resolved.is_italic());
        assert!(
            resolved.display_label().to_ascii_lowercase().contains("calibri"),
            "expected Calibri match, got: {}",
            resolved.display_label()
        );

        // Verify iterative style/MT/PS suffix stripping matches exact Windows fonts:
        for (raw, bold, italic, expected_sub) in [
            ("Arial-ItalicMT", false, true, "arial"),
            ("Arial,Italic", false, true, "arial"),
            ("Arial-BoldItalicMT", true, true, "arial"),
            ("TimesNewRomanPS-BoldItalicMT", true, true, "times"),
            ("LiberationSans-Italic", false, true, "arial"),
        ] {
            let found = crate::fonts::find_matching_system_font(raw, bold, italic)
                .unwrap_or_else(|| panic!("expected Windows font match for {raw}"));
            assert!(
                found.family_name.to_ascii_lowercase().contains(expected_sub),
                "{raw} matched unexpected family {}",
                found.family_name
            );
            assert_eq!(found.is_italic, italic, "italic mismatch for {raw}");
            assert_eq!(found.weight >= 600, bold, "bold mismatch for {raw}");
        }
    }
}

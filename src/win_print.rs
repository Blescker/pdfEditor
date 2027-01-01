use crate::pdf_render::PdfRenderer;
use anyhow::{Result, anyhow};

#[cfg(windows)]
pub fn print_pdf_bytes(pdf_bytes: Vec<u8>, current_page: usize, doc_title: &str) -> Result<String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HORZRES,
        SRCCOPY, StretchDIBits, VERTRES,
    };
    use windows::Win32::Storage::Xps::{DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
    use windows::Win32::UI::Controls::Dialogs::{
        PD_ALLPAGES, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC, PRINTDLGW, PrintDlgW,
    };
    use windows::core::PCWSTR;

    let renderer = PdfRenderer::from_bytes(pdf_bytes)?;
    let page_count = renderer.page_count();
    if page_count == 0 {
        return Err(anyhow!("El PDF no tiene páginas para imprimir."));
    }

    let mut pd = PRINTDLGW {
        lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
        Flags: PD_RETURNDC | PD_NOSELECTION | PD_ALLPAGES,
        nFromPage: (current_page as u16).saturating_add(1),
        nToPage: (current_page as u16).saturating_add(1),
        nMinPage: 1,
        nMaxPage: page_count.min(u16::MAX as usize) as u16,
        nCopies: 1,
        ..Default::default()
    };

    // SAFETY: Win32 PrintDlgW opens the standard modal OS print dialog and populates hDC when accepted.
    let accepted = unsafe { PrintDlgW(&mut pd) };
    if !accepted.as_bool() {
        return Ok("Impresión cancelada.".to_string());
    }

    let hdc = pd.hDC;
    if hdc.is_invalid() {
        if !pd.hDevMode.is_invalid() {
            unsafe {
                let _ = GlobalFree(Some(pd.hDevMode));
            }
        }
        if !pd.hDevNames.is_invalid() {
            unsafe {
                let _ = GlobalFree(Some(pd.hDevNames));
            }
        }
        return Err(anyhow!("No se obtuvo un contexto de impresión válido."));
    }

    let (start_idx, end_idx) = if (pd.Flags.0 & PD_PAGENUMS.0) != 0 {
        let from = pd.nFromPage.max(1) as usize - 1;
        let to = pd.nToPage.max(pd.nFromPage).min(page_count as u16) as usize - 1;
        (from.min(page_count - 1), to.min(page_count - 1))
    } else {
        (0, page_count - 1)
    };

    let mut title_utf16: Vec<u16> = doc_title.encode_utf16().chain(Some(0)).collect();
    let doc_info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(title_utf16.as_mut_ptr()),
        ..Default::default()
    };

    let print_res = (|| -> Result<usize> {
        let job_id = unsafe { StartDocW(hdc, &doc_info) };
        if job_id <= 0 {
            return Err(anyhow!("Windows StartDocW falló al iniciar la impresión."));
        }

        let dev_w = unsafe { GetDeviceCaps(Some(hdc), HORZRES) }.max(1);
        let dev_h = unsafe { GetDeviceCaps(Some(hdc), VERTRES) }.max(1);
        let copies = pd.nCopies.max(1);
        let mut printed_pages = 0usize;

        for _copy in 0..copies {
            for page_idx in start_idx..=end_idx {
                let (pt_w, pt_h) = renderer.page_dimensions(page_idx).unwrap_or((595.0, 842.0));
                // Render at ~250-300 DPI (scale ~3.5x), capped at 3200px to print crisply and quickly.
                let max_dim = pt_w.max(pt_h).max(1.0);
                let scale = (3.5_f32).min(3200.0 / max_dim);
                let rendered = renderer.render_page(page_idx, scale)?;

                // Convert RGBA -> BGRA for Windows GDI top-down DIB.
                let mut bgra = rendered.rgba;
                for px in bgra.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: rendered.width as i32,
                        biHeight: -(rendered.height as i32), // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                // Fit page onto printer printable area preserving aspect ratio.
                let scale_x = dev_w as f64 / rendered.width as f64;
                let scale_y = dev_h as f64 / rendered.height as f64;
                let fit = scale_x.min(scale_y);
                let dst_w = (rendered.width as f64 * fit).round() as i32;
                let dst_h = (rendered.height as f64 * fit).round() as i32;
                let dst_x = (dev_w - dst_w) / 2;
                let dst_y = (dev_h - dst_h) / 2;

                unsafe {
                    if StartPage(hdc) <= 0 {
                        let _ = EndDoc(hdc);
                        return Err(anyhow!("Error iniciando página de impresión."));
                    }
                    let _ = StretchDIBits(
                        hdc,
                        dst_x,
                        dst_y,
                        dst_w,
                        dst_h,
                        0,
                        0,
                        rendered.width as i32,
                        rendered.height as i32,
                        Some(bgra.as_ptr() as *const c_void),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                    let _ = EndPage(hdc);
                }
                printed_pages += 1;
            }
        }

        unsafe {
            let _ = EndDoc(hdc);
        }
        Ok(printed_pages)
    })();

    unsafe {
        let _ = DeleteDC(hdc);
        if !pd.hDevMode.is_invalid() {
            let _ = GlobalFree(Some(pd.hDevMode));
        }
        if !pd.hDevNames.is_invalid() {
            let _ = GlobalFree(Some(pd.hDevNames));
        }
    }

    let pages = print_res?;
    Ok(format!("Enviadas {pages} página(s) a la impresora."))
}

#[cfg(not(windows))]
pub fn print_pdf_bytes(_pdf_bytes: Vec<u8>, _current_page: usize, _doc_title: &str) -> Result<String> {
    Err(anyhow!("La impresión nativa solo está implementada en Windows."))
}

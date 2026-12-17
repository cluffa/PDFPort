use crate::error::{PdfPortError, Result};
use crate::flate::{AcrobatFlateProfile, compress_acrobat};
use crate::pdf::object::encode_pdf_literal_bytes;
use crate::portfolio::split_stem_ext;
use image::GenericImageView;

/// Returns `true` if `filename` has a raster image extension supported by the image-to-PDF converter.
pub fn is_convertible_image(filename: &str, data: &[u8]) -> bool {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext_match = matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp"
    );
    if !ext_match {
        return false;
    }
    // Verify bytes look like a valid image (don't corrupt non-image files with a fake extension).
    is_jpeg_bytes(data) || image::guess_format(data).is_ok()
}

/// Convert a supported raster image (JPEG, PNG, GIF, BMP, TIFF, WebP) into a single-page PDF 1.6
/// document matching Acrobat's image-to-PDF embedding conventions.
///
/// - JPEG images are embedded losslessly via `/DCTDecode` passthrough (no re-encoding).
/// - Other formats (PNG, GIF, BMP, TIFF, WebP) are decoded and embedded losslessly via `/FlateDecode`,
///   preserving alpha channels as an 8-bit `/DeviceGray` `/SMask` when transparency is present.
///
/// Returns `(new_pdf_filename, pdf_bytes)`.
pub fn image_to_pdf(
    filename: &str,
    data: &[u8],
    creation_date: &str,
    mod_date: &str,
) -> Result<(String, Vec<u8>)> {
    let (stem, _) = split_stem_ext(filename);
    let pdf_name = format!("{stem}.pdf");

    if is_jpeg_bytes(data)
        && let Some((w, h, components)) = parse_jpeg_dimensions(data)
    {
        let (color_space, proc_set, extra_decode) = match components {
            1 => ("/DeviceGray", "/ImageB", ""),
            4 => ("/DeviceCMYK", "/ImageC", "/Decode[1 0 1 0 1 0 1 0]"),
            _ => ("/DeviceRGB", "/ImageC", ""),
        };
        let pdf = build_single_image_pdf(
            w,
            h,
            color_space,
            proc_set,
            "/DCTDecode",
            extra_decode,
            data,
            None,
            creation_date,
            mod_date,
        );
        return Ok((pdf_name, pdf));
    }

    let img = image::load_from_memory(data)
        .map_err(|e| PdfPortError::InvalidArgument(format!("failed to decode image '{filename}': {e}")))?;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(PdfPortError::InvalidArgument(format!(
            "image '{filename}' has zero dimensions"
        )));
    }

    let color = img.color();
    if color.has_alpha() {
        let rgba = img.to_rgba8();
        let pixel_count = (w as usize) * (h as usize);
        let mut rgb = Vec::with_capacity(pixel_count * 3);
        let mut alpha = Vec::with_capacity(pixel_count);
        let mut has_transparency = false;
        for px in rgba.pixels() {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
            alpha.push(px[3]);
            if px[3] < 255 {
                has_transparency = true;
            }
        }
        let rgb_compressed = compress_acrobat(&rgb, AcrobatFlateProfile::EmbeddedFile)?;
        let smask = if has_transparency {
            Some(compress_acrobat(&alpha, AcrobatFlateProfile::EmbeddedFile)?)
        } else {
            None
        };
        let pdf = build_single_image_pdf(
            w,
            h,
            "/DeviceRGB",
            "/ImageC",
            "/FlateDecode",
            "",
            &rgb_compressed,
            smask.as_deref(),
            creation_date,
            mod_date,
        );
        return Ok((pdf_name, pdf));
    }

    if matches!(color, image::ColorType::L8 | image::ColorType::L16) {
        let gray = img.to_luma8();
        let gray_compressed = compress_acrobat(gray.as_raw(), AcrobatFlateProfile::EmbeddedFile)?;
        let pdf = build_single_image_pdf(
            w,
            h,
            "/DeviceGray",
            "/ImageB",
            "/FlateDecode",
            "",
            &gray_compressed,
            None,
            creation_date,
            mod_date,
        );
        return Ok((pdf_name, pdf));
    }

    let rgb = img.to_rgb8();
    let rgb_compressed = compress_acrobat(rgb.as_raw(), AcrobatFlateProfile::EmbeddedFile)?;
    let pdf = build_single_image_pdf(
        w,
        h,
        "/DeviceRGB",
        "/ImageC",
        "/FlateDecode",
        "",
        &rgb_compressed,
        None,
        creation_date,
        mod_date,
    );
    Ok((pdf_name, pdf))
}

#[allow(clippy::too_many_arguments)]
fn build_single_image_pdf(
    width: u32,
    height: u32,
    color_space: &str,
    proc_set: &str,
    filter: &str,
    extra_decode: &str,
    image_stream: &[u8],
    smask_stream: Option<&[u8]>,
    creation_date: &str,
    mod_date: &str,
) -> Vec<u8> {
    let page_w = width as f64;
    let page_h = height as f64;

    // Objects:
    // 1: Catalog
    // 2: Pages
    // 3: Page
    // 4: Page Contents stream
    // 5: Image XObject
    // 6: Info (or SMask if present, and 7: Info)
    let (smask_obj, info_obj) = if smask_stream.is_some() {
        (Some(6u32), 7u32)
    } else {
        (None, 6u32)
    };
    let total_objs = info_obj + 1;

    let mut out = Vec::with_capacity(image_stream.len() + 2048);
    out.extend_from_slice(b"%PDF-1.6\r%\xe2\xe3\xcf\xd3\r\n");

    let mut offsets: Vec<usize> = vec![0; total_objs as usize];

    // 1: Catalog
    offsets[1] = out.len();
    out.extend_from_slice(b"1 0 obj\r<</Pages 2 0 R/Type/Catalog>>\rendobj\r");

    // 2: Pages
    offsets[2] = out.len();
    out.extend_from_slice(b"2 0 obj\r<</Count 1/Kids[3 0 R]/Type/Pages>>\rendobj\r");

    // 3: Page
    offsets[3] = out.len();
    let page_dict = format!(
        "3 0 obj\r<</Contents 4 0 R/CropBox[0.0 0.0 {page_w:.1} {page_h:.1}]/MediaBox[0.0 0.0 {page_w:.1} {page_h:.1}]/Parent 2 0 R/Resources<</ProcSet[/PDF{proc_set}]/XObject<</Im0 5 0 R>>>>/Rotate 0/Type/Page>>\rendobj\r"
    );
    out.extend_from_slice(page_dict.as_bytes());

    // 4: Contents
    offsets[4] = out.len();
    let content = format!("q\n{width} 0 0 {height} 0 0 cm\n/Im0 Do\nQ\n");
    out.extend_from_slice(
        format!(
            "4 0 obj\r<</Length {}>>stream\r\n",
            content.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(content.as_bytes());
    out.extend_from_slice(b"\rendstream\rendobj\r");

    // 5: Image XObject
    offsets[5] = out.len();
    let smask_entry = match smask_obj {
        Some(n) => format!("/SMask {n} 0 R"),
        None => String::new(),
    };
    let img_dict = format!(
        "5 0 obj\r<</BitsPerComponent 8/ColorSpace{color_space}{extra_decode}/Filter{filter}/Height {height}/Length {}/Name/X{smask_entry}/Subtype/Image/Type/XObject/Width {width}>>stream\r\n",
        image_stream.len()
    );
    out.extend_from_slice(img_dict.as_bytes());
    out.extend_from_slice(image_stream);
    out.extend_from_slice(b"\rendstream\rendobj\r");

    // Optional 6: SMask
    if let (Some(n), Some(smask_data)) = (smask_obj, smask_stream) {
        offsets[n as usize] = out.len();
        let smask_dict = format!(
            "{n} 0 obj\r<</BitsPerComponent 8/ColorSpace/DeviceGray/Filter/FlateDecode/Height {height}/Length {}/Subtype/Image/Type/XObject/Width {width}>>stream\r\n",
            smask_data.len()
        );
        out.extend_from_slice(smask_dict.as_bytes());
        out.extend_from_slice(smask_data);
        out.extend_from_slice(b"\rendstream\rendobj\r");
    }

    // Info
    offsets[info_obj as usize] = out.len();
    out.extend_from_slice(format!("{info_obj} 0 obj\r<</CreationDate").as_bytes());
    out.extend_from_slice(&encode_pdf_literal_bytes(creation_date.as_bytes()));
    out.extend_from_slice(b"/Creator(PdfPort)/ModDate");
    out.extend_from_slice(&encode_pdf_literal_bytes(mod_date.as_bytes()));
    out.extend_from_slice(b"/Producer(PdfPort Image Conversion)>>\rendobj\r");

    // Cross-reference table
    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\r\n0 {total_objs}\r\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\r\n<</Info {info_obj} 0 R/Root 1 0 R/Size {total_objs}>>\r\nstartxref\r\n{xref_offset}\r\n%%EOF\r\n"
        )
        .as_bytes(),
    );
    out
}

fn is_jpeg_bytes(data: &[u8]) -> bool {
    data.len() > 4 && data[0] == 0xFF && data[1] == 0xD8
}

/// Minimal JPEG SOF parser returning `(width, height, num_components)`.
fn parse_jpeg_dimensions(data: &[u8]) -> Option<(u32, u32, u8)> {
    let mut i = 2usize;
    while i + 4 < data.len() {
        while i < data.len() && data[i] != 0xFF {
            i += 1;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 8 {
            let h = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let w = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            let comps = data[i + 7];
            if w > 0 && h > 0 {
                return Some((w, h, comps));
            }
        }
        i += seg_len;
    }
    None
}

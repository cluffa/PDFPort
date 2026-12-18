use crate::error::{PdfPortError, Result};
use crate::flate::{AcrobatFlateProfile, compress_acrobat, decompress_raw_deflate};
use crate::pdf::object::encode_pdf_literal_bytes;
use crate::portfolio::split_stem_ext;
use image::GenericImageView;
use std::collections::BTreeMap;

/// Returns `true` if `filename` has a `.docx` extension and valid ZIP local file header magic.
pub fn is_convertible_docx(filename: &str, data: &[u8]) -> bool {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    ext == "docx" && data.len() >= 4 && &data[0..4] == b"PK\x03\x04"
}

/// Convert a Microsoft Word `.docx` document into a multi-page PDF 1.6 document purely in Rust
/// with zero external runtime dependencies.
///
/// Returns `(new_pdf_filename, pdf_bytes)`.
pub fn docx_to_pdf(
    filename: &str,
    data: &[u8],
    creation_date: &str,
    mod_date: &str,
) -> Result<(String, Vec<u8>)> {
    let (name, bytes, _) = docx_to_pdf_with_warnings(filename, data, creation_date, mod_date)?;
    Ok((name, bytes))
}

/// Convert a `.docx` document to PDF and also return human-readable warnings for any complex
/// Word features detected (such as merged table cells, charts/SmartArt, text boxes, floating
/// images, equations, headers/footers, or non-Latin characters) where exporting to PDF directly
/// from Word first is recommended for exact layout.
pub fn docx_to_pdf_with_warnings(
    filename: &str,
    data: &[u8],
    creation_date: &str,
    mod_date: &str,
) -> Result<(String, Vec<u8>, Vec<String>)> {
    let (stem, _) = split_stem_ext(filename);
    let pdf_name = format!("{stem}.pdf");

    let (entries, all_names) = read_zip_entries_with_names(data)?;
    let doc_xml = entries
        .get("word/document.xml")
        .ok_or_else(|| PdfPortError::InvalidArgument(format!("'{filename}' is missing word/document.xml")))?;
    let doc_str = std::str::from_utf8(doc_xml)
        .map_err(|_| PdfPortError::InvalidArgument(format!("'{filename}' has non-UTF-8 document.xml")))?;

    let rels = entries
        .get("word/_rels/document.xml.rels")
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(parse_rels_xml)
        .unwrap_or_default();

    let (blocks, mut warnings) = parse_document_xml_with_warnings(doc_str, &all_names);
    let pdf_bytes = render_blocks_to_pdf(&blocks, &rels, &entries, creation_date, mod_date)?;
    warnings.sort();
    warnings.dedup();
    Ok((pdf_name, pdf_bytes, warnings))
}

/// Inspect a `.docx` archive and return any detected complex-feature limitations without rendering.
pub fn detect_docx_limitations(data: &[u8]) -> Vec<String> {
    let Ok((entries, all_names)) = read_zip_entries_with_names(data) else {
        return Vec::new();
    };
    let Some(doc_xml) = entries.get("word/document.xml") else {
        return Vec::new();
    };
    let Ok(doc_str) = std::str::from_utf8(doc_xml) else {
        return Vec::new();
    };
    let (_, mut warnings) = parse_document_xml_with_warnings(doc_str, &all_names);
    warnings.sort();
    warnings.dedup();
    warnings
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency ZIP reader (Stored + Deflate via zlib-rs)
// ---------------------------------------------------------------------------

fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]))
}

fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

type ZipContents = (BTreeMap<String, Vec<u8>>, Vec<String>);

fn read_zip_entries_with_names(data: &[u8]) -> Result<ZipContents> {
    if data.len() < 22 {
        return Err(PdfPortError::InvalidArgument("invalid ZIP/DOCX: file too short".into()));
    }

    // Locate End of Central Directory record (PK\x05\x06) searching backwards up to 65 KB.
    let search_start = data.len().saturating_sub(65557);
    let mut eocd_pos = None;
    for pos in (search_start..=data.len() - 22).rev() {
        if &data[pos..pos + 4] == b"PK\x05\x06" {
            eocd_pos = Some(pos);
            break;
        }
    }
    let eocd = eocd_pos
        .ok_or_else(|| PdfPortError::InvalidArgument("invalid ZIP/DOCX: missing EOCD".into()))?;

    let total_entries = read_u16_le(data, eocd + 10).unwrap_or(0) as usize;
    let cd_offset = read_u32_le(data, eocd + 16).unwrap_or(0) as usize;

    let mut entries = BTreeMap::new();
    let mut all_names = Vec::with_capacity(total_entries);
    let mut pos = cd_offset;

    for _ in 0..total_entries {
        if pos + 46 > data.len() || &data[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let method = read_u16_le(data, pos + 10).unwrap_or(0);
        let comp_size = read_u32_le(data, pos + 20).unwrap_or(0) as usize;
        let name_len = read_u16_le(data, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_u16_le(data, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_u16_le(data, pos + 32).unwrap_or(0) as usize;
        let local_header_off = read_u32_le(data, pos + 42).unwrap_or(0) as usize;

        let name_start = pos + 46;
        let name_end = name_start.saturating_add(name_len);
        if name_end > data.len() {
            break;
        }
        let name = String::from_utf8_lossy(&data[name_start..name_end]).replace('\\', "/");
        pos = name_end.saturating_add(extra_len).saturating_add(comment_len);
        all_names.push(name.clone());

        // Only extract entries we actually need (document.xml, rels, media images)
        let needed = name == "word/document.xml"
            || name == "word/_rels/document.xml.rels"
            || name.starts_with("word/media/");
        if !needed {
            continue;
        }

        if local_header_off + 30 > data.len()
            || &data[local_header_off..local_header_off + 4] != b"PK\x03\x04"
        {
            continue;
        }
        let l_name_len = read_u16_le(data, local_header_off + 26).unwrap_or(0) as usize;
        let l_extra_len = read_u16_le(data, local_header_off + 28).unwrap_or(0) as usize;
        let payload_start = local_header_off + 30 + l_name_len + l_extra_len;
        let payload_end = payload_start.saturating_add(comp_size);
        if payload_end > data.len() {
            continue;
        }
        let raw_payload = &data[payload_start..payload_end];

        let decoded = match method {
            0 => raw_payload.to_vec(),
            8 => decompress_raw_deflate(raw_payload)?,
            _ => continue,
        };
        entries.insert(name, decoded);
    }

    Ok((entries, all_names))
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency streaming XML tokenizer
// ---------------------------------------------------------------------------

enum XmlEvent<'a> {
    Start {
        name: &'a str,
        attrs: Vec<(&'a str, String)>,
        empty: bool,
    },
    End {
        name: &'a str,
    },
    Text(String),
}

fn tokenize_xml(src: &str) -> Vec<XmlEvent<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut events = Vec::new();

    while i < len {
        if bytes[i] == b'<' {
            // Comments <!-- ... -->
            if i + 4 <= len && &bytes[i..i + 4] == b"<!--" {
                if let Some(rel) = src[i + 4..].find("-->") {
                    i += 4 + rel + 3;
                } else {
                    break;
                }
                continue;
            }
            // CDATA <![CDATA[ ... ]]>
            if i + 9 <= len && &bytes[i..i + 9] == b"<![CDATA[" {
                if let Some(rel) = src[i + 9..].find("]]>") {
                    events.push(XmlEvent::Text(src[i + 9..i + 9 + rel].to_string()));
                    i += 9 + rel + 3;
                } else {
                    break;
                }
                continue;
            }
            // Processing instructions <?...?> or declarations <!...>
            if i + 1 < len && (bytes[i + 1] == b'?' || bytes[i + 1] == b'!') {
                if let Some(rel) = src[i + 2..].find('>') {
                    i += 2 + rel + 1;
                } else {
                    break;
                }
                continue;
            }
            // End tag </name>
            if i + 1 < len && bytes[i + 1] == b'/' {
                let start = i + 2;
                if let Some(rel) = src[start..].find('>') {
                    let name = src[start..start + rel].trim();
                    events.push(XmlEvent::End { name });
                    i = start + rel + 1;
                } else {
                    break;
                }
                continue;
            }
            // Start / empty tag <name attr="val" ... />
            i += 1;
            let name_start = i;
            while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
            {
                i += 1;
            }
            let name = &src[name_start..i];
            let mut attrs = Vec::new();
            let mut empty = false;

            while i < len {
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i >= len {
                    break;
                }
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>' {
                    empty = true;
                    i += 2;
                    break;
                }
                if bytes[i] == b'>' {
                    i += 1;
                    break;
                }
                let attr_start = i;
                while i < len
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'='
                    && bytes[i] != b'>'
                    && bytes[i] != b'/'
                {
                    i += 1;
                }
                let attr_name = &src[attr_start..i];
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut attr_val = String::new();
                if i < len && bytes[i] == b'=' {
                    i += 1;
                    while i < len && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                        let quote = bytes[i];
                        i += 1;
                        let val_start = i;
                        while i < len && bytes[i] != quote {
                            i += 1;
                        }
                        attr_val = unescape_xml(&src[val_start..i]);
                        if i < len {
                            i += 1;
                        }
                    }
                }
                if !attr_name.is_empty() {
                    attrs.push((attr_name, attr_val));
                }
            }
            if !name.is_empty() {
                events.push(XmlEvent::Start { name, attrs, empty });
            }
        } else {
            let text_start = i;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            if i > text_start {
                events.push(XmlEvent::Text(unescape_xml(&src[text_start..i])));
            }
        }
    }

    events
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..semi];
            match ent {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    if let Ok(cp) = u32::from_str_radix(&ent[2..], 16)
                        && let Some(ch) = char::from_u32(cp)
                    {
                        out.push(ch);
                    }
                }
                _ if ent.starts_with('#') => {
                    if let Ok(cp) = ent[1..].parse::<u32>()
                        && let Some(ch) = char::from_u32(cp)
                    {
                        out.push(ch);
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn get_attr<'a>(attrs: &'a [(&'a str, String)], key_local: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| local_name(k) == key_local)
        .map(|(_, v)| v.as_str())
}

fn parse_rels_xml(xml: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for ev in tokenize_xml(xml) {
        if let XmlEvent::Start { name, attrs, .. } = ev
            && local_name(name) == "Relationship"
            && let (Some(id), Some(target)) = (get_attr(&attrs, "Id"), get_attr(&attrs, "Target"))
        {
            let clean = target.trim_start_matches('/');
            let full = if clean.starts_with("word/") {
                clean.to_string()
            } else {
                format!("word/{}", clean.trim_start_matches("./"))
            };
            map.insert(id.to_string(), full);
        }
    }
    map
}

// ---------------------------------------------------------------------------
// OOXML Document Model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
enum RunItem {
    Text {
        text: String,
        bold: bool,
        italic: bool,
        underline: bool,
        size_pt: Option<f32>,
        color_rgb: Option<(f32, f32, f32)>,
    },
    LineBreak,
    PageBreak,
    Image {
        rid: String,
    },
}

#[derive(Debug, Clone)]
struct DocParagraph {
    heading_level: u8, // 0 = body, 1..=6 = heading
    align: TextAlign,
    is_list_item: bool,
    list_level: u8,
    runs: Vec<RunItem>,
}

impl Default for DocParagraph {
    fn default() -> Self {
        Self {
            heading_level: 0,
            align: TextAlign::Left,
            is_list_item: false,
            list_level: 0,
            runs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct DocTable {
    rows: Vec<Vec<Vec<DocParagraph>>>,
}

#[derive(Debug, Clone)]
enum DocBlock {
    Paragraph(DocParagraph),
    Table(DocTable),
}

fn parse_hex_color(s: &str) -> Option<(f32, f32, f32)> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 || hex.eq_ignore_ascii_case("auto") {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
    Some((r, g, b))
}

fn parse_heading_level(style: &str) -> u8 {
    let lower = style.to_ascii_lowercase();
    if lower == "title" || lower == "heading1" || lower == "heading 1" || lower == "h1" {
        1
    } else if lower == "subtitle" || lower == "heading2" || lower == "heading 2" || lower == "h2" {
        2
    } else if lower == "heading3" || lower == "heading 3" || lower == "h3" {
        3
    } else if lower.starts_with("heading") {
        4
    } else {
        0
    }
}

fn parse_document_xml_with_warnings(xml: &str, zip_names: &[String]) -> (Vec<DocBlock>, Vec<String>) {
    let mut warnings: Vec<String> = Vec::new();
    let mut add_warn = |msg: &str| {
        if !warnings.iter().any(|w| w == msg) {
            warnings.push(msg.to_string());
        }
    };

    if zip_names
        .iter()
        .any(|n| n.starts_with("word/header") || n.starts_with("word/footer"))
    {
        add_warn("headers/footers");
    }
    if zip_names
        .iter()
        .any(|n| n.starts_with("word/charts/") || n.starts_with("word/diagrams/"))
    {
        add_warn("charts or SmartArt");
    }

    let mut blocks = Vec::new();
    let mut in_table = false;
    let mut table_depth = 0usize;
    let mut cur_table = DocTable::default();
    let mut cur_row: Vec<Vec<DocParagraph>> = Vec::new();
    let mut cur_cell: Vec<DocParagraph> = Vec::new();
    let mut in_cell = false;

    let mut in_para = false;
    let mut cur_para = DocParagraph::default();
    let mut in_ppr = false;
    let mut in_numpr = false;

    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_text = false;
    let mut run_bold = false;
    let mut run_italic = false;
    let mut run_underline = false;
    let mut run_size_pt: Option<f32> = None;
    let mut run_color: Option<(f32, f32, f32)> = None;
    let mut run_text_buf = String::new();

    for ev in tokenize_xml(xml) {
        match ev {
            XmlEvent::Start { name, attrs, empty } => {
                let ln = local_name(name);
                match ln {
                    "tbl" => {
                        table_depth += 1;
                        if table_depth > 1 {
                            add_warn("nested tables");
                        } else {
                            in_table = true;
                            cur_table = DocTable::default();
                        }
                    }
                    "gridSpan" => {
                        if get_attr(&attrs, "val")
                            .and_then(|v| v.parse::<u32>().ok())
                            .is_some_and(|n| n > 1)
                        {
                            add_warn("merged table cells");
                        }
                    }
                    "vMerge" => add_warn("merged table cells"),
                    "anchor" => add_warn("floating/wrapped images"),
                    "txbxContent" | "wsp" | "shape" => add_warn("text boxes or shapes"),
                    "oMath" | "oMathPara" => add_warn("math equations"),
                    "footnoteReference" | "endnoteReference" => add_warn("footnotes/endnotes"),
                    "commentReference" | "ins" | "del" => add_warn("tracked changes or comments"),
                    "cols" => {
                        if get_attr(&attrs, "num")
                            .and_then(|v| v.parse::<u32>().ok())
                            .is_some_and(|n| n > 1)
                        {
                            add_warn("multi-column layout");
                        }
                    }
                    "tr" if in_table && table_depth == 1 => {
                        cur_row = Vec::new();
                    }
                    "tc" if in_table && table_depth == 1 => {
                        in_cell = true;
                        cur_cell = Vec::new();
                    }
                    "p" => {
                        in_para = true;
                        cur_para = DocParagraph::default();
                    }
                    "pPr" if in_para => {
                        in_ppr = true;
                    }
                    "pStyle" if in_ppr => {
                        if let Some(v) = get_attr(&attrs, "val") {
                            cur_para.heading_level = parse_heading_level(v);
                        }
                    }
                    "jc" if in_ppr => {
                        if let Some(v) = get_attr(&attrs, "val") {
                            cur_para.align = match v.to_ascii_lowercase().as_str() {
                                "center" => TextAlign::Center,
                                "right" | "end" => TextAlign::Right,
                                _ => TextAlign::Left,
                            };
                        }
                    }
                    "numPr" if in_ppr => {
                        in_numpr = true;
                        cur_para.is_list_item = true;
                    }
                    "ilvl" if in_numpr => {
                        if let Some(v) = get_attr(&attrs, "val")
                            && let Ok(lvl) = v.parse::<u8>()
                        {
                            cur_para.list_level = lvl.min(6);
                        }
                    }
                    "r" if in_para => {
                        in_run = true;
                        run_bold = false;
                        run_italic = false;
                        run_underline = false;
                        run_size_pt = None;
                        run_color = None;
                        run_text_buf.clear();
                    }
                    "rPr" if in_run => {
                        in_rpr = true;
                    }
                    "b" if in_rpr => {
                        let val = get_attr(&attrs, "val").unwrap_or("1");
                        run_bold = val != "0" && !val.eq_ignore_ascii_case("false");
                    }
                    "i" if in_rpr => {
                        let val = get_attr(&attrs, "val").unwrap_or("1");
                        run_italic = val != "0" && !val.eq_ignore_ascii_case("false");
                    }
                    "u" if in_rpr => {
                        let val = get_attr(&attrs, "val").unwrap_or("single");
                        run_underline = !val.eq_ignore_ascii_case("none");
                    }
                    "sz" if in_rpr => {
                        if let Some(v) = get_attr(&attrs, "val")
                            && let Ok(half_pts) = v.parse::<f32>()
                            && half_pts > 0.0
                        {
                            run_size_pt = Some((half_pts / 2.0).clamp(6.0, 48.0));
                        }
                    }
                    "color" if in_rpr => {
                        if let Some(v) = get_attr(&attrs, "val") {
                            run_color = parse_hex_color(v);
                        }
                    }
                    "t" if in_run && !empty => {
                        in_text = true;
                    }
                    "tab" if in_run => {
                        run_text_buf.push_str("    ");
                    }
                    "br" if in_run => {
                        if !run_text_buf.is_empty() {
                            cur_para.runs.push(RunItem::Text {
                                text: std::mem::take(&mut run_text_buf),
                                bold: run_bold,
                                italic: run_italic,
                                underline: run_underline,
                                size_pt: run_size_pt,
                                color_rgb: run_color,
                            });
                        }
                        let is_page = get_attr(&attrs, "type")
                            .is_some_and(|t| t.eq_ignore_ascii_case("page"));
                        cur_para.runs.push(if is_page {
                            RunItem::PageBreak
                        } else {
                            RunItem::LineBreak
                        });
                    }
                    "blip" if in_para => {
                        if let Some(rid) = get_attr(&attrs, "embed") {
                            if !run_text_buf.is_empty() {
                                cur_para.runs.push(RunItem::Text {
                                    text: std::mem::take(&mut run_text_buf),
                                    bold: run_bold,
                                    italic: run_italic,
                                    underline: run_underline,
                                    size_pt: run_size_pt,
                                    color_rgb: run_color,
                                });
                            }
                            cur_para.runs.push(RunItem::Image {
                                rid: rid.to_string(),
                            });
                        }
                    }
                    "imagedata" if in_para => {
                        if let Some(rid) = get_attr(&attrs, "id") {
                            cur_para.runs.push(RunItem::Image {
                                rid: rid.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
                if empty {
                    match ln {
                        "pPr" => in_ppr = false,
                        "numPr" => in_numpr = false,
                        "rPr" => in_rpr = false,
                        "r" => in_run = false,
                        "p" => {
                            in_para = false;
                            if in_cell {
                                cur_cell.push(std::mem::take(&mut cur_para));
                            } else if !in_table {
                                blocks.push(DocBlock::Paragraph(std::mem::take(&mut cur_para)));
                            }
                        }
                        _ => {}
                    }
                }
            }
            XmlEvent::Text(txt) => {
                if in_text {
                    if txt.chars().any(|c| !is_winansi_representable(c)) {
                        add_warn("non-Latin characters");
                    }
                    run_text_buf.push_str(&txt);
                }
            }
            XmlEvent::End { name } => match local_name(name) {
                "t" => in_text = false,
                "rPr" => in_rpr = false,
                "r" => {
                    if !run_text_buf.is_empty() {
                        cur_para.runs.push(RunItem::Text {
                            text: std::mem::take(&mut run_text_buf),
                            bold: run_bold,
                            italic: run_italic,
                            underline: run_underline,
                            size_pt: run_size_pt,
                            color_rgb: run_color,
                        });
                    }
                    in_run = false;
                }
                "numPr" => in_numpr = false,
                "pPr" => in_ppr = false,
                "p" => {
                    in_para = false;
                    if in_cell {
                        cur_cell.push(std::mem::take(&mut cur_para));
                    } else if !in_table {
                        blocks.push(DocBlock::Paragraph(std::mem::take(&mut cur_para)));
                    }
                }
                "tc" if in_table && table_depth == 1 => {
                    in_cell = false;
                    cur_row.push(std::mem::take(&mut cur_cell));
                }
                "tr" if in_table && table_depth == 1 => {
                    if !cur_row.is_empty() {
                        cur_table.rows.push(std::mem::take(&mut cur_row));
                    }
                }
                "tbl" if table_depth > 0 => {
                    table_depth -= 1;
                    if table_depth == 0 {
                        in_table = false;
                        if !cur_table.rows.is_empty() {
                            blocks.push(DocBlock::Table(std::mem::take(&mut cur_table)));
                        }
                    }
                }
                _ => {}
            },
        }
    }

    (blocks, warnings)
}

fn is_winansi_representable(c: char) -> bool {
    if c == '?' {
        return true;
    }
    char_to_winansi(c) != b'?'
}

// ---------------------------------------------------------------------------
// WinAnsi encoding & Helvetica character width metrics
// ---------------------------------------------------------------------------

fn char_to_winansi(c: char) -> u8 {
    let cp = c as u32;
    if (0x20..=0x7E).contains(&cp) {
        return cp as u8;
    }
    if (0xA0..=0xFF).contains(&cp) {
        return cp as u8;
    }
    match c {
        '\u{20AC}' => 0x80, // €
        '\u{201A}' => 0x82, // ‚
        '\u{0192}' => 0x83, // ƒ
        '\u{201E}' => 0x84, // „
        '\u{2026}' => 0x85, // …
        '\u{2020}' => 0x86, // †
        '\u{2021}' => 0x87, // ‡
        '\u{02C6}' => 0x88, // ˆ
        '\u{2030}' => 0x89, // ‰
        '\u{0160}' => 0x8A, // Š
        '\u{2039}' => 0x8B, // ‹
        '\u{0152}' => 0x8C, // Œ
        '\u{017D}' => 0x8E, // Ž
        '\u{2018}' => 0x91, // ‘
        '\u{2019}' => 0x92, // ’
        '\u{201C}' => 0x93, // “
        '\u{201D}' => 0x94, // ”
        '\u{2022}' => 0x95, // •
        '\u{2013}' => 0x96, // –
        '\u{2014}' => 0x97, // —
        '\u{02DC}' => 0x98, // ˜
        '\u{2122}' => 0x99, // ™
        '\u{0161}' => 0x9A, // š
        '\u{203A}' => 0x9B, // ›
        '\u{0153}' => 0x9C, // œ
        '\u{017E}' => 0x9E, // ž
        '\u{0178}' => 0x9F, // Ÿ
        '\t' | '\n' | '\r' => b' ',
        _ => b'?',
    }
}

fn encode_winansi(s: &str) -> Vec<u8> {
    s.chars().map(char_to_winansi).collect()
}

/// Approximate Helvetica glyph width in 1/1000 em units for accurate line wrapping.
fn helvetica_width_em(byte: u8, bold: bool) -> f32 {
    let base: u16 = match byte {
        b' ' | 0xA0 => 278,
        b'!' | b'I' | b'i' | b'l' | b'.' | b',' | b':' | b';' | b'\'' | b'|' => 278,
        b'j' => 222,
        b'f' | b't' | b'r' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'/' | b'\\' => 333,
        b'"' | b'-' => 355,
        b'1' | b'?' | b'c' | b'k' | b's' | b'v' | b'x' | b'y' | b'z' | b'J' => 500,
        b'a' | b'b' | b'd' | b'e' | b'g' | b'h' | b'n' | b'o' | b'p' | b'q' | b'u'
        | b'0' | b'2'..=b'9' | b'$' | b'#' | b'+' | b'=' | b'<' | b'>' | b'~' | b'^' => 556,
        b'F' | b'L' | b'T' | b'Z' | b'E' | b'P' | b'S' | b'B' | b'K' | b'V' | b'X' | b'Y'
        | b'A' | b'&' => 667,
        b'C' | b'D' | b'H' | b'N' | b'R' | b'U' | b'w' => 722,
        b'G' | b'O' | b'Q' => 778,
        b'm' | b'M' => 833,
        b'W' => 944,
        b'@' => 1015,
        b'%' => 889,
        0x95 => 350, // bullet •
        0x96 => 556, // en-dash
        0x97 => 1000, // em-dash
        0x85 => 1000, // ellipsis
        0x91 | 0x92 => 222,
        0x93 | 0x94 => 333,
        _ => 556,
    };
    let mult = if bold { 1.06 } else { 1.0 };
    (base as f32 / 1000.0) * mult
}

fn measure_winansi(bytes: &[u8], font_size: f32, bold: bool) -> f32 {
    bytes.iter().map(|&b| helvetica_width_em(b, bold) * font_size).sum()
}

// ---------------------------------------------------------------------------
// PDF Multi-Page Layout & Writer
// ---------------------------------------------------------------------------

const PAGE_W: f32 = 612.0;
const PAGE_H: f32 = 792.0;
const MARGIN_X: f32 = 54.0;
const MARGIN_TOP: f32 = 54.0;
const MARGIN_BOTTOM: f32 = 54.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN_X;

struct EmbeddedImg {
    name: String,
    width: u32,
    height: u32,
    color_space: &'static str,
    filter: &'static str,
    bytes: Vec<u8>,
}

#[derive(Clone)]
struct StyledSpan {
    bytes: Vec<u8>,
    width: f32,
    font_key: &'static str,
    size_pt: f32,
    underline: bool,
    color_rgb: (f32, f32, f32),
}

struct PdfLayouter {
    pages: Vec<Vec<u8>>,
    cur: Vec<u8>,
    y: f32,
    images: Vec<EmbeddedImg>,
}

impl PdfLayouter {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            cur: Vec::with_capacity(4096),
            y: PAGE_H - MARGIN_TOP,
            images: Vec::new(),
        }
    }

    fn new_page(&mut self) {
        if !self.cur.is_empty() || self.pages.is_empty() {
            self.pages.push(std::mem::take(&mut self.cur));
        }
        self.y = PAGE_H - MARGIN_TOP;
    }

    fn ensure_space(&mut self, height: f32) {
        if self.y - height < MARGIN_BOTTOM && !self.cur.is_empty() {
            self.new_page();
        }
    }

    fn finish(mut self) -> (Vec<Vec<u8>>, Vec<EmbeddedImg>) {
        if !self.cur.is_empty() || self.pages.is_empty() {
            self.pages.push(self.cur);
        }
        (self.pages, self.images)
    }

    fn push_cmd(&mut self, s: &str) {
        self.cur.extend_from_slice(s.as_bytes());
    }

    fn draw_paragraph(
        &mut self,
        para: &DocParagraph,
        rels: &BTreeMap<String, String>,
        zip_entries: &BTreeMap<String, Vec<u8>>,
        left_x: f32,
        max_w: f32,
        in_table_cell: bool,
    ) {
        let (default_size, default_bold, space_before, space_after) = match para.heading_level {
            1 => (18.0, true, 12.0, 6.0),
            2 => (14.5, true, 10.0, 5.0),
            3 => (12.5, true, 8.0, 4.0),
            4..=6 => (11.5, true, 6.0, 3.0),
            _ => (10.5, false, 0.0, if in_table_cell { 2.0 } else { 6.0 }),
        };

        if !in_table_cell && space_before > 0.0 && self.y < PAGE_H - MARGIN_TOP - 1.0 {
            self.y -= space_before;
        }

        let indent = if para.is_list_item {
            16.0 + (para.list_level as f32) * 14.0
        } else {
            0.0
        };
        let eff_left = left_x + indent;
        let eff_w = (max_w - indent).max(40.0);

        if para.runs.is_empty() {
            if !in_table_cell {
                self.ensure_space(default_size * 1.35);
                self.y -= default_size * 0.9;
            }
            return;
        }

        let mut line_spans: Vec<StyledSpan> = Vec::new();
        let mut line_w = 0.0f32;
        let mut line_max_size = default_size;
        let mut first_line = true;

        let flush_line = |this: &mut Self,
                          spans: &mut Vec<StyledSpan>,
                          lw: &mut f32,
                          lsize: &mut f32,
                          is_first: &mut bool| {
            let line_h = (*lsize) * 1.36;
            if !in_table_cell {
                this.ensure_space(line_h);
            }
            let baseline_y = this.y - (*lsize);
            let start_x = match para.align {
                TextAlign::Center => eff_left + ((eff_w - *lw).max(0.0) / 2.0),
                TextAlign::Right => eff_left + (eff_w - *lw).max(0.0),
                TextAlign::Left => eff_left,
            };

            // Draw bullet on first line of list items
            if *is_first && para.is_list_item {
                let bullet_x = (eff_left - 12.0).max(left_x);
                this.push_cmd(&format!(
                    "0 0 0 rg BT /F1 {:.2} Tf 1 0 0 1 {:.2} {:.2} Tm (\\225) Tj ET\n",
                    default_size, bullet_x, baseline_y
                ));
            }

            let mut x = start_x;
            for sp in spans.iter() {
                if !sp.bytes.is_empty() {
                    let (r, g, b) = sp.color_rgb;
                    let lit = encode_pdf_literal_bytes(&sp.bytes);
                    this.push_cmd(&format!(
                        "{r:.3} {g:.3} {b:.3} rg BT {} {:.2} Tf 1 0 0 1 {:.2} {:.2} Tm ",
                        sp.font_key, sp.size_pt, x, baseline_y
                    ));
                    this.cur.extend_from_slice(&lit);
                    this.push_cmd(" Tj ET\n");
                    if sp.underline {
                        let uy = baseline_y - 1.5;
                        this.push_cmd(&format!(
                            "{r:.3} {g:.3} {b:.3} RG 0.6 w {:.2} {:.2} m {:.2} {:.2} l S\n",
                            x,
                            uy,
                            x + sp.width,
                            uy
                        ));
                    }
                    x += sp.width;
                }
            }
            this.y -= line_h;
            spans.clear();
            *lw = 0.0;
            *lsize = default_size;
            *is_first = false;
        };

        for item in &para.runs {
            match item {
                RunItem::PageBreak => {
                    if !line_spans.is_empty() {
                        flush_line(self, &mut line_spans, &mut line_w, &mut line_max_size, &mut first_line);
                    }
                    if !in_table_cell {
                        self.new_page();
                    }
                }
                RunItem::LineBreak => {
                    flush_line(self, &mut line_spans, &mut line_w, &mut line_max_size, &mut first_line);
                }
                RunItem::Image { rid } => {
                    if !line_spans.is_empty() {
                        flush_line(self, &mut line_spans, &mut line_w, &mut line_max_size, &mut first_line);
                    }
                    if let Some(target_path) = rels.get(rid)
                        && let Some(img_bytes) = zip_entries.get(target_path)
                    {
                        self.draw_embedded_image(img_bytes, eff_left, eff_w, in_table_cell);
                    }
                }
                RunItem::Text {
                    text,
                    bold,
                    italic,
                    underline,
                    size_pt,
                    color_rgb,
                } => {
                    let eff_bold = *bold || default_bold;
                    let font_key = match (eff_bold, *italic) {
                        (false, false) => "/F1",
                        (true, false) => "/F2",
                        (false, true) => "/F3",
                        (true, true) => "/F4",
                    };
                    let fsize = size_pt.unwrap_or(default_size);
                    let color = color_rgb.unwrap_or((0.12, 0.12, 0.12));

                    for token in split_words_preserving_spaces(text) {
                        let enc = encode_winansi(token);
                        let tok_w = measure_winansi(&enc, fsize, eff_bold);

                        if line_w > 0.0 && line_w + tok_w > eff_w && !token.trim().is_empty() {
                            flush_line(
                                self,
                                &mut line_spans,
                                &mut line_w,
                                &mut line_max_size,
                                &mut first_line,
                            );
                        }

                        // Skip leading whitespace at the start of a wrapped line
                        if line_w == 0.0 && token.trim().is_empty() {
                            continue;
                        }

                        // Hard-break overly long single words (e.g., URLs) that exceed eff_w
                        if tok_w > eff_w {
                            let mut chunk_bytes = Vec::new();
                            let mut chunk_w = 0.0f32;
                            for &b in &enc {
                                let bw = helvetica_width_em(b, eff_bold) * fsize;
                                if chunk_w + bw > eff_w && !chunk_bytes.is_empty() {
                                    line_spans.push(StyledSpan {
                                        bytes: std::mem::take(&mut chunk_bytes),
                                        width: chunk_w,
                                        font_key,
                                        size_pt: fsize,
                                        underline: *underline,
                                        color_rgb: color,
                                    });
                                    line_w += chunk_w;
                                    line_max_size = line_max_size.max(fsize);
                                    flush_line(
                                        self,
                                        &mut line_spans,
                                        &mut line_w,
                                        &mut line_max_size,
                                        &mut first_line,
                                    );
                                    chunk_w = 0.0;
                                }
                                chunk_bytes.push(b);
                                chunk_w += bw;
                            }
                            if !chunk_bytes.is_empty() {
                                line_spans.push(StyledSpan {
                                    bytes: chunk_bytes,
                                    width: chunk_w,
                                    font_key,
                                    size_pt: fsize,
                                    underline: *underline,
                                    color_rgb: color,
                                });
                                line_w += chunk_w;
                                line_max_size = line_max_size.max(fsize);
                            }
                        } else {
                            line_spans.push(StyledSpan {
                                bytes: enc,
                                width: tok_w,
                                font_key,
                                size_pt: fsize,
                                underline: *underline,
                                color_rgb: color,
                            });
                            line_w += tok_w;
                            line_max_size = line_max_size.max(fsize);
                        }
                    }
                }
            }
        }

        if !line_spans.is_empty() {
            flush_line(self, &mut line_spans, &mut line_w, &mut line_max_size, &mut first_line);
        }

        if !in_table_cell {
            self.y -= space_after;
        }
    }

    fn draw_embedded_image(
        &mut self,
        raw_bytes: &[u8],
        left_x: f32,
        max_w: f32,
        in_table_cell: bool,
    ) {
        let Ok(img) = image::load_from_memory(raw_bytes) else {
            return;
        };
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return;
        }

        let is_jpeg = raw_bytes.len() >= 3 && raw_bytes[0] == 0xFF && raw_bytes[1] == 0xD8;
        let (filter, color_space, encoded_bytes) = if is_jpeg {
            ("/DCTDecode", "/DeviceRGB", raw_bytes.to_vec())
        } else {
            let rgb = img.to_rgb8();
            let Ok(flated) = compress_acrobat(rgb.as_raw(), AcrobatFlateProfile::EmbeddedFile)
            else {
                return;
            };
            ("/FlateDecode", "/DeviceRGB", flated)
        };

        let img_idx = self.images.len() + 1;
        let name = format!("Im{img_idx}");
        self.images.push(EmbeddedImg {
            name: name.clone(),
            width: w,
            height: h,
            color_space,
            filter,
            bytes: encoded_bytes,
        });

        let max_h = if in_table_cell { 180.0 } else { 420.0 };
        let scale = (max_w / (w as f32)).min(max_h / (h as f32)).min(0.75);
        let draw_w = (w as f32) * scale;
        let draw_h = (h as f32) * scale;

        if !in_table_cell {
            self.ensure_space(draw_h + 8.0);
        }
        let img_y = self.y - draw_h;
        self.push_cmd(&format!(
            "q {:.2} 0 0 {:.2} {:.2} {:.2} cm /{name} Do Q\n",
            draw_w, draw_h, left_x, img_y
        ));
        self.y = img_y - 8.0;
    }

    fn draw_table(
        &mut self,
        table: &DocTable,
        rels: &BTreeMap<String, String>,
        zip_entries: &BTreeMap<String, Vec<u8>>,
    ) {
        let col_count = table.rows.iter().map(|r| r.len()).max().unwrap_or(0);
        if col_count == 0 {
            return;
        }
        let col_w = CONTENT_W / (col_count as f32);
        let pad_x = 5.0;
        let pad_y = 4.0;

        for (row_idx, row) in table.rows.iter().enumerate() {
            // Measure row height by laying out each cell into a temporary buffer
            let mut max_cell_h = 18.0f32;
            let mut cell_buffers: Vec<Vec<u8>> = Vec::with_capacity(col_count);

            for ci in 0..col_count {
                let mut tmp = PdfLayouter::new();
                tmp.y = 0.0;
                if let Some(cell_paras) = row.get(ci) {
                    for p in cell_paras {
                        tmp.draw_paragraph(p, rels, zip_entries, 0.0, (col_w - 2.0 * pad_x).max(20.0), true);
                    }
                }
                let used_h = (-tmp.y) + 2.0 * pad_y;
                max_cell_h = max_cell_h.max(used_h);
                cell_buffers.push(tmp.cur);
            }

            self.ensure_space(max_cell_h + 2.0);
            let row_top = self.y;
            let row_bot = row_top - max_cell_h;

            // Subtle header row background shading
            if row_idx == 0 {
                self.push_cmd(&format!(
                    "0.945 0.955 0.965 rg {:.2} {:.2} {:.2} {:.2} re f\n",
                    MARGIN_X, row_bot, CONTENT_W, max_cell_h
                ));
            }

            // Draw cell contents & borders
            for (ci, buf) in cell_buffers.iter().enumerate() {
                let cx = MARGIN_X + (ci as f32) * col_w;
                if !buf.is_empty() {
                    self.push_cmd(&format!("q 1 0 0 1 {:.2} {:.2} cm\n", cx + pad_x, row_top - pad_y));
                    self.cur.extend_from_slice(buf);
                    self.push_cmd("Q\n");
                }
                self.push_cmd(&format!(
                    "0.78 0.80 0.82 RG 0.5 w {:.2} {:.2} {:.2} {:.2} re S\n",
                    cx, row_bot, col_w, max_cell_h
                ));
            }

            self.y = row_bot;
        }
        self.y -= 8.0;
    }
}

fn split_words_preserving_spaces(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let is_space = bytes[i].is_ascii_whitespace();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() == is_space {
            i += 1;
        }
        out.push(&s[start..i]);
    }
    out
}

fn render_blocks_to_pdf(
    blocks: &[DocBlock],
    rels: &BTreeMap<String, String>,
    zip_entries: &BTreeMap<String, Vec<u8>>,
    creation_date: &str,
    mod_date: &str,
) -> Result<Vec<u8>> {
    let mut layouter = PdfLayouter::new();
    for block in blocks {
        match block {
            DocBlock::Paragraph(p) => {
                layouter.draw_paragraph(p, rels, zip_entries, MARGIN_X, CONTENT_W, false);
            }
            DocBlock::Table(t) => {
                layouter.draw_table(t, rels, zip_entries);
            }
        }
    }
    let (pages, images) = layouter.finish();

    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3..=6: Fonts (/F1 Helvetica, /F2 Bold, /F3 Oblique, /F4 BoldOblique)
    // 7: Info
    // 8..8+images.len(): Image XObjects
    // Next: pairs of (Page, ContentStream)
    let first_img_obj = 8usize;
    let first_page_obj = first_img_obj + images.len();

    let mut page_obj_nums = Vec::with_capacity(pages.len());
    for i in 0..pages.len() {
        page_obj_nums.push(first_page_obj + i * 2);
    }

    let mut xobj_dict = String::new();
    if !images.is_empty() {
        xobj_dict.push_str("/XObject<<");
        for (i, img) in images.iter().enumerate() {
            xobj_dict.push_str(&format!("/{} {} 0 R", img.name, first_img_obj + i));
        }
        xobj_dict.push_str(">>");
    }

    let mut out = Vec::with_capacity(4096 + pages.len() * 1024);
    out.extend_from_slice(b"%PDF-1.6\r%\xE2\xE3\xCF\xD3\r\n");

    let mut offsets: Vec<usize> = vec![0]; // 1-indexed

    let push_obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, num: usize, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{num} 0 obj\r\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\r\nendobj\r\n");
    };

    // 1: Catalog
    push_obj(&mut out, &mut offsets, 1, b"<</Type/Catalog/Pages 2 0 R>>");

    // 2: Pages
    let kids: Vec<String> = page_obj_nums.iter().map(|n| format!("{n} 0 R")).collect();
    let pages_dict = format!("<</Type/Pages/Count {}/Kids[{}]>>", pages.len(), kids.join(" "));
    push_obj(&mut out, &mut offsets, 2, pages_dict.as_bytes());

    // 3..6: Base-14 Fonts
    push_obj(&mut out, &mut offsets, 3, b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>");
    push_obj(&mut out, &mut offsets, 4, b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Bold/Encoding/WinAnsiEncoding>>");
    push_obj(&mut out, &mut offsets, 5, b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Oblique/Encoding/WinAnsiEncoding>>");
    push_obj(&mut out, &mut offsets, 6, b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica-BoldOblique/Encoding/WinAnsiEncoding>>");

    // 7: Info
    let mut info = Vec::new();
    info.extend_from_slice(b"<</CreationDate");
    info.extend_from_slice(&encode_pdf_literal_bytes(creation_date.as_bytes()));
    info.extend_from_slice(b"/Creator(PdfPort DOCX Converter)/ModDate");
    info.extend_from_slice(&encode_pdf_literal_bytes(mod_date.as_bytes()));
    info.extend_from_slice(b"/Producer(PdfPort)>>");
    push_obj(&mut out, &mut offsets, 7, &info);

    // Image XObjects
    for (i, img) in images.iter().enumerate() {
        let obj_num = first_img_obj + i;
        let mut body = Vec::with_capacity(img.bytes.len() + 160);
        body.extend_from_slice(
            format!(
                "<</Type/XObject/Subtype/Image/Width {}/Height {}/ColorSpace{}/BitsPerComponent 8/Filter{}/Length {}>>stream\r\n",
                img.width, img.height, img.color_space, img.filter, img.bytes.len()
            )
            .as_bytes(),
        );
        body.extend_from_slice(&img.bytes);
        body.extend_from_slice(b"\r\nendstream");
        push_obj(&mut out, &mut offsets, obj_num, &body);
    }

    // Pages + Content Streams
    for (i, content) in pages.iter().enumerate() {
        let page_num = first_page_obj + i * 2;
        let stream_num = page_num + 1;
        let page_dict = format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {PAGE_W:.0} {PAGE_H:.0}]/Resources<</Font<</F1 3 0 R/F2 4 0 R/F3 5 0 R/F4 6 0 R>>{xobj_dict}>>/Contents {stream_num} 0 R>>"
        );
        push_obj(&mut out, &mut offsets, page_num, page_dict.as_bytes());

        let compressed = compress_acrobat(content, AcrobatFlateProfile::EmbeddedFile)?;
        let mut sbody = Vec::with_capacity(compressed.len() + 64);
        sbody.extend_from_slice(
            format!("<</Filter/FlateDecode/Length {}>>stream\r\n", compressed.len()).as_bytes(),
        );
        sbody.extend_from_slice(&compressed);
        sbody.extend_from_slice(b"\r\nendstream");
        push_obj(&mut out, &mut offsets, stream_num, &sbody);
    }

    // Classic XRef table + Trailer
    let xref_offset = out.len();
    let total_objs = offsets.len();
    out.extend_from_slice(format!("xref\r\n0 {total_objs}\r\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\r\n<</Size {total_objs}/Root 1 0 R/Info 7 0 R>>\r\nstartxref\r\n{xref_offset}\r\n%%EOF\r\n"
        )
        .as_bytes(),
    );

    Ok(out)
}

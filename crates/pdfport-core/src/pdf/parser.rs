use crate::error::{PdfPortError, Result};
use crate::flate::{decode_png_predictor, decompress_flate};
use crate::pdf::object::PdfObject;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum XrefEntry {
    Free,
    InFile { offset: usize, generation: u16 },
    Compressed { obj_stm: u32, index: usize },
}

#[derive(Debug, Clone, Serialize)]
pub struct RawObjectSummary {
    pub obj_num: u32,
    pub location: String,
    pub obj_type: String,
    pub compressed_len: Option<usize>,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub struct PdfDocument {
    pub version: String,
    pub raw_bytes: Vec<u8>,
    pub xref: BTreeMap<u32, XrefEntry>,
    pub trailer: BTreeMap<String, PdfObject>,
    pub objects: BTreeMap<u32, PdfObject>,
}

impl PdfDocument {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let header_end = data
            .iter()
            .position(|&b| b == b'\r' || b == b'\n')
            .ok_or_else(|| PdfPortError::InvalidPdf("missing PDF header line".into()))?;
        let header = std::str::from_utf8(&data[..header_end])
            .map_err(|_| PdfPortError::InvalidPdf("non-UTF8 PDF header".into()))?;
        let version = header
            .strip_prefix("%PDF-")
            .ok_or_else(|| PdfPortError::InvalidPdf(format!("bad header: {header}")))?
            .to_string();

        // Locate last `startxref`
        let startxref_offset = find_last_startxref(data)?;

        let mut xref = BTreeMap::new();
        let mut trailer = BTreeMap::new();
        let mut visited_xrefs = Vec::new();
        let mut cur_offset = Some(startxref_offset);

        while let Some(off) = cur_offset {
            if visited_xrefs.contains(&off) {
                break;
            }
            visited_xrefs.push(off);
            let (section_xref, section_trailer) = parse_xref_at(data, off)?;
            // Newer sections take precedence over `/Prev` sections.
            for (k, v) in section_xref {
                xref.entry(k).or_insert(v);
            }
            for (k, v) in &section_trailer {
                trailer.entry(k.clone()).or_insert_with(|| v.clone());
            }
            cur_offset = section_trailer
                .get("Prev")
                .and_then(|o| o.as_int())
                .map(|v| v as usize);
        }

        let mut doc = Self {
            version,
            raw_bytes: data.to_vec(),
            xref,
            trailer,
            objects: BTreeMap::new(),
        };

        // Preload all top-level indirect objects (including ObjStms), then unpack ObjStm objects.
        let top_level: Vec<(u32, usize)> = doc
            .xref
            .iter()
            .filter_map(|(&num, entry)| match entry {
                XrefEntry::InFile { offset, .. } => Some((num, *offset)),
                _ => None,
            })
            .collect();

        for (num, offset) in top_level {
            if let Ok(obj) = parse_indirect_object_at(data, offset) {
                doc.objects.insert(num, obj);
            }
        }

        // Unpack all `/Type /ObjStm` streams
        let objstm_nums: Vec<u32> = doc
            .objects
            .iter()
            .filter_map(|(&num, obj)| {
                let d = obj.as_dict()?;
                if d.get("Type").and_then(|t| t.as_name()) == Some("ObjStm") {
                    Some(num)
                } else {
                    None
                }
            })
            .collect();

        for stm_num in objstm_nums {
            let decoded = doc.decode_stream_by_num(stm_num)?;
            let (n, first) = {
                let d = doc.objects[&stm_num]
                    .as_dict()
                    .ok_or_else(|| PdfPortError::InvalidPdf("ObjStm missing dict".into()))?;
                let n = d
                    .get("N")
                    .and_then(|v| v.as_int())
                    .ok_or_else(|| PdfPortError::InvalidPdf("ObjStm missing /N".into()))?
                    as usize;
                let first = d
                    .get("First")
                    .and_then(|v| v.as_int())
                    .ok_or_else(|| PdfPortError::InvalidPdf("ObjStm missing /First".into()))?
                    as usize;
                (n, first)
            };

            let header_str = std::str::from_utf8(&decoded[..first])
                .map_err(|_| PdfPortError::InvalidPdf("ObjStm header not ASCII".into()))?;
            let tokens: Vec<usize> = header_str
                .split_whitespace()
                .filter_map(|t| t.parse::<usize>().ok())
                .collect();
            if tokens.len() < n * 2 {
                return Err(PdfPortError::InvalidPdf("ObjStm header truncated".into()));
            }

            for i in 0..n {
                let obj_num = tokens[i * 2] as u32;
                let rel_off = tokens[i * 2 + 1];
                let start = first + rel_off;
                let end = if i + 1 < n {
                    first + tokens[(i + 1) * 2 + 1]
                } else {
                    decoded.len()
                };
                if start <= end && end <= decoded.len() {
                    let mut p = Parser::new(&decoded[start..end]);
                    if let Ok(obj) = p.parse_object() {
                        doc.objects.entry(obj_num).or_insert(obj);
                    }
                }
            }
        }

        Ok(doc)
    }

    pub fn get(&self, num: u32) -> Option<&PdfObject> {
        self.objects.get(&num)
    }

    pub fn resolve<'a>(&'a self, obj: &'a PdfObject) -> Result<&'a PdfObject> {
        let mut current = obj;
        for _ in 0..16 {
            match current {
                PdfObject::Ref(n, g) => {
                    current = self
                        .objects
                        .get(n)
                        .ok_or(PdfPortError::MissingObject(*n, *g))?;
                }
                _ => return Ok(current),
            }
        }
        Err(PdfPortError::InvalidPdf("indirect reference loop".into()))
    }

    pub fn resolve_dict<'a>(
        &'a self,
        obj: &'a PdfObject,
    ) -> Result<&'a BTreeMap<String, PdfObject>> {
        self.resolve(obj)?
            .as_dict()
            .ok_or_else(|| PdfPortError::InvalidPdf("expected dictionary".into()))
    }

    pub fn root_dict(&self) -> Result<&BTreeMap<String, PdfObject>> {
        let root_ref = self
            .trailer
            .get("Root")
            .ok_or_else(|| PdfPortError::InvalidPdf("trailer missing /Root".into()))?;
        self.resolve_dict(root_ref)
    }

    pub fn decode_stream_by_num(&self, num: u32) -> Result<Vec<u8>> {
        let obj = self
            .objects
            .get(&num)
            .ok_or(PdfPortError::MissingObject(num, 0))?;
        self.decode_stream(obj)
    }

    pub fn decode_stream(&self, obj: &PdfObject) -> Result<Vec<u8>> {
        let resolved = self.resolve(obj)?;
        let (dict, raw) = resolved
            .as_stream()
            .ok_or_else(|| PdfPortError::InvalidPdf("expected stream object".into()))?;
        decode_stream_bytes(dict, raw, self)
    }

    pub fn raw_object_summaries(&self) -> Vec<RawObjectSummary> {
        self.objects
            .iter()
            .map(|(&obj_num, obj)| {
                let location = match self.xref.get(&obj_num) {
                    Some(XrefEntry::InFile { offset, .. }) => format!("offset {offset}"),
                    Some(XrefEntry::Compressed { obj_stm, index }) => {
                        format!("ObjStm {obj_stm}[{index}]")
                    }
                    _ => "unknown".into(),
                };
                let (obj_type, compressed_len) = match obj {
                    PdfObject::Stream { dict, data } => {
                        let t = dict
                            .get("Type")
                            .and_then(|v| v.as_name())
                            .or_else(|| dict.get("Subtype").and_then(|v| v.as_name()))
                            .unwrap_or("Stream")
                            .to_string();
                        (format!("Stream/{t}"), Some(data.len()))
                    }
                    PdfObject::Dict(d) => {
                        let t = d
                            .get("Type")
                            .and_then(|v| v.as_name())
                            .or_else(|| {
                                if d.contains_key("Linearized") {
                                    Some("Linearized")
                                } else if d.contains_key("adobe:Order") {
                                    Some("CollectionItem")
                                } else if d.contains_key("Subtype") {
                                    d.get("Subtype").and_then(|v| v.as_name())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or("Dict")
                            .to_string();
                        (t, None)
                    }
                    PdfObject::Array(_) => ("Array".into(), None),
                    PdfObject::Name(n) => (format!("Name(/{n})"), None),
                    _ => ("Primitive".into(), None),
                };
                let preview = summarize_object(obj);
                RawObjectSummary {
                    obj_num,
                    location,
                    obj_type,
                    compressed_len,
                    preview,
                }
            })
            .collect()
    }
}

fn summarize_object(obj: &PdfObject) -> String {
    match obj {
        PdfObject::Dict(d) | PdfObject::Stream { dict: d, .. } => {
            let keys: Vec<String> = d.keys().take(8).map(|k| format!("/{k}")).collect();
            let suffix = if d.len() > 8 {
                format!(" (+{} more)", d.len() - 8)
            } else {
                String::new()
            };
            format!("<<{}>>{}", keys.join(" "), suffix)
        }
        PdfObject::Array(a) => format!("[{} items]", a.len()),
        PdfObject::Name(n) => format!("/{n}"),
        PdfObject::Int(i) => i.to_string(),
        PdfObject::Real(r) => format!("{r}"),
        PdfObject::Bool(b) => b.to_string(),
        PdfObject::Null => "null".into(),
        PdfObject::Ref(n, g) => format!("{n} {g} R"),
        PdfObject::Str(b) => format!("({} bytes)", b.len()),
    }
}

fn decode_stream_bytes(
    dict: &BTreeMap<String, PdfObject>,
    raw: &[u8],
    doc: &PdfDocument,
) -> Result<Vec<u8>> {
    let filter_obj = match dict.get("Filter") {
        Some(f) => Some(doc.resolve(f)?),
        None => None,
    };

    let filters: Vec<&str> = match filter_obj {
        None => Vec::new(),
        Some(PdfObject::Name(n)) => vec![n.as_str()],
        Some(PdfObject::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_name())
            .collect(),
        _ => Vec::new(),
    };

    if filters.is_empty() {
        return Ok(raw.to_vec());
    }

    let mut buf = raw.to_vec();
    for (idx, filter) in filters.iter().enumerate() {
        match *filter {
            "FlateDecode" => {
                buf = decompress_flate(&buf)?;
                let parms = dict.get("DecodeParms").and_then(|p| {
                    let resolved = doc.resolve(p).ok()?;
                    match resolved {
                        PdfObject::Dict(d) => Some(d),
                        PdfObject::Array(a) => a.get(idx)?.as_dict(),
                        _ => None,
                    }
                });
                if let Some(p) = parms {
                    let predictor = p.get("Predictor").and_then(|v| v.as_int()).unwrap_or(1);
                    if (10..=15).contains(&predictor) {
                        let cols = p.get("Columns").and_then(|v| v.as_int()).unwrap_or(1) as usize;
                        buf = decode_png_predictor(&buf, cols)?;
                    }
                }
            }
            other => {
                return Err(PdfPortError::Unsupported(format!(
                    "stream filter /{other} not supported"
                )));
            }
        }
    }
    Ok(buf)
}

fn find_last_startxref(data: &[u8]) -> Result<usize> {
    let needle = b"startxref";
    let start = data
        .windows(needle.len())
        .rposition(|w| w == needle)
        .ok_or_else(|| PdfPortError::InvalidPdf("missing startxref".into()))?;
    let mut p = Parser::new(&data[start + needle.len()..]);
    p.skip_ws();
    let offset = p.parse_int()?;
    if offset < 0 || offset as usize >= data.len() {
        return Err(PdfPortError::InvalidPdf(format!(
            "invalid startxref offset {offset}"
        )));
    }
    Ok(offset as usize)
}

fn parse_xref_at(
    data: &[u8],
    offset: usize,
) -> Result<(BTreeMap<u32, XrefEntry>, BTreeMap<String, PdfObject>)> {
    let mut p = Parser::new(data);
    p.pos = offset;
    p.skip_ws();
    if p.starts_with(b"xref") {
        parse_classic_xref(&mut p)
    } else {
        parse_xref_stream(data, offset)
    }
}

fn parse_classic_xref(
    p: &mut Parser<'_>,
) -> Result<(BTreeMap<u32, XrefEntry>, BTreeMap<String, PdfObject>)> {
    p.expect_bytes(b"xref")?;
    p.skip_ws();
    let mut table = BTreeMap::new();
    while !p.starts_with(b"trailer") {
        let start_obj = p.parse_int()? as u32;
        p.skip_ws();
        let count = p.parse_int()? as u32;
        p.skip_ws();
        for i in 0..count {
            let off = p.parse_int()? as usize;
            p.skip_ws();
            let generation = p.parse_int()? as u16;
            p.skip_ws();
            let flag = p.next_byte().ok_or_else(|| PdfPortError::InvalidPdf("EOF in xref".into()))?;
            p.skip_ws();
            let entry = if flag == b'n' {
                XrefEntry::InFile { offset: off, generation }
            } else {
                XrefEntry::Free
            };
            table.insert(start_obj + i, entry);
        }
    }
    p.expect_bytes(b"trailer")?;
    p.skip_ws();
    let trailer_obj = p.parse_object()?;
    let trailer = match trailer_obj {
        PdfObject::Dict(d) => d,
        _ => return Err(PdfPortError::InvalidPdf("trailer is not a dict".into())),
    };
    Ok((table, trailer))
}

fn parse_xref_stream(
    data: &[u8],
    offset: usize,
) -> Result<(BTreeMap<u32, XrefEntry>, BTreeMap<String, PdfObject>)> {
    let obj = parse_indirect_object_at(data, offset)?;
    let (dict, raw) = obj
        .as_stream()
        .ok_or_else(|| PdfPortError::InvalidPdf("XRef object is not a stream".into()))?;

    // Decode stream (Flate + PNG predictor)
    let mut buf = raw.to_vec();
    if dict.get("Filter").and_then(|v| v.as_name()) == Some("FlateDecode") {
        buf = decompress_flate(&buf)?;
        if let Some(parms) = dict.get("DecodeParms").and_then(|v| v.as_dict()) {
            let predictor = parms.get("Predictor").and_then(|v| v.as_int()).unwrap_or(1);
            if (10..=15).contains(&predictor) {
                let cols = parms.get("Columns").and_then(|v| v.as_int()).unwrap_or(1) as usize;
                buf = decode_png_predictor(&buf, cols)?;
            }
        }
    }

    let w_arr = dict
        .get("W")
        .and_then(|v| v.as_array())
        .ok_or_else(|| PdfPortError::InvalidPdf("XRef stream missing /W".into()))?;
    if w_arr.len() != 3 {
        return Err(PdfPortError::InvalidPdf("XRef /W must have 3 entries".into()));
    }
    let w0 = w_arr[0].as_int().unwrap_or(0) as usize;
    let w1 = w_arr[1].as_int().unwrap_or(0) as usize;
    let w2 = w_arr[2].as_int().unwrap_or(0) as usize;
    let entry_len = w0 + w1 + w2;

    let size = dict
        .get("Size")
        .and_then(|v| v.as_int())
        .ok_or_else(|| PdfPortError::InvalidPdf("XRef missing /Size".into()))? as u32;

    let index_pairs: Vec<(u32, u32)> = match dict.get("Index").and_then(|v| v.as_array()) {
        Some(arr) => arr
            .as_chunks::<2>().0.iter()
            .map(|c| {
                (
                    c[0].as_int().unwrap_or(0) as u32,
                    c[1].as_int().unwrap_or(0) as u32,
                )
            })
            .collect(),
        None => vec![(0, size)],
    };

    let mut table = BTreeMap::new();
    let mut cursor = 0usize;
    for (start, count) in index_pairs {
        for i in 0..count {
            if cursor + entry_len > buf.len() {
                break;
            }
            let f0 = if w0 == 0 {
                1
            } else {
                read_be_uint(&buf[cursor..cursor + w0])
            };
            let f1 = read_be_uint(&buf[cursor + w0..cursor + w0 + w1]);
            let f2 = read_be_uint(&buf[cursor + w0 + w1..cursor + entry_len]);
            cursor += entry_len;

            let entry = match f0 {
                0 => XrefEntry::Free,
                1 => XrefEntry::InFile {
                    offset: f1 as usize,
                    generation: f2 as u16,
                },
                2 => XrefEntry::Compressed {
                    obj_stm: f1 as u32,
                    index: f2 as usize,
                },
                _ => XrefEntry::Free,
            };
            table.insert(start + i, entry);
        }
    }

    Ok((table, dict.clone()))
}

fn read_be_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | (b as u64);
    }
    v
}

pub fn parse_indirect_object_at(data: &[u8], offset: usize) -> Result<PdfObject> {
    let mut p = Parser::new(data);
    p.pos = offset;
    p.skip_ws();
    let _obj_num = p.parse_int()?;
    p.skip_ws();
    let _gen_num = p.parse_int()?;
    p.skip_ws();
    p.expect_bytes(b"obj")?;
    p.skip_ws();
    let obj = p.parse_object()?;
    p.skip_ws();
    if let PdfObject::Dict(dict) = obj {
        if p.starts_with(b"stream") {
            p.pos += 6;
            if p.starts_with(b"\r\n") {
                p.pos += 2;
            } else if p.peek() == Some(b'\n') || p.peek() == Some(b'\r') {
                p.pos += 1;
            }
            let stream_start = p.pos;
            let len = match dict.get("Length").and_then(|v| v.as_int()) {
                Some(l) if l >= 0 => l as usize,
                _ => {
                    // Fallback: search for `endstream`
                    let rem = &data[stream_start..];
                    let pos = rem
                        .windows(9)
                        .position(|w| w == b"endstream")
                        .ok_or_else(|| PdfPortError::InvalidPdf("missing endstream".into()))?;
                    let mut end = pos;
                    if end > 0 && rem[end - 1] == b'\n' {
                        end -= 1;
                    }
                    if end > 0 && rem[end - 1] == b'\r' {
                        end -= 1;
                    }
                    end
                }
            };
            if stream_start + len > data.len() {
                return Err(PdfPortError::InvalidPdf("stream extends past EOF".into()));
            }
            return Ok(PdfObject::Stream {
                dict,
                data: data[stream_start..stream_start + len].to_vec(),
            });
        }
        return Ok(PdfObject::Dict(dict));
    }
    Ok(obj)
}

pub struct Parser<'a> {
    data: &'a [u8],
    pub pos: usize,
}

impl<'a> Parser<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.data[self.pos..].starts_with(prefix)
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<()> {
        if self.starts_with(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err(PdfPortError::InvalidPdf(format!(
                "expected {:?} at offset {}",
                String::from_utf8_lossy(expected),
                self.pos
            )))
        }
    }

    pub fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if is_ws(b) {
                self.pos += 1;
            } else if b == b'%' {
                while let Some(c) = self.next_byte() {
                    if c == b'\r' || c == b'\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    pub fn parse_object(&mut self) -> Result<PdfObject> {
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| PdfPortError::InvalidPdf("unexpected EOF".into()))?;
        match b {
            b'<' if self.starts_with(b"<<") => self.parse_dict(),
            b'<' => self.parse_hex_string(),
            b'(' => self.parse_literal_string(),
            b'[' => self.parse_array(),
            b'/' => self.parse_name(),
            b't' if self.starts_with(b"true") => {
                self.pos += 4;
                Ok(PdfObject::Bool(true))
            }
            b'f' if self.starts_with(b"false") => {
                self.pos += 5;
                Ok(PdfObject::Bool(false))
            }
            b'n' if self.starts_with(b"null") => {
                self.pos += 4;
                Ok(PdfObject::Null)
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.parse_number_or_ref(),
            _ => Err(PdfPortError::InvalidPdf(format!(
                "unexpected byte 0x{b:02x} ({}) at offset {}",
                b as char, self.pos
            ))),
        }
    }

    fn parse_dict(&mut self) -> Result<PdfObject> {
        self.expect_bytes(b"<<")?;
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.starts_with(b">>") {
                self.pos += 2;
                break;
            }
            let key = match self.parse_name()? {
                PdfObject::Name(n) => n,
                _ => unreachable!(),
            };
            let val = self.parse_object()?;
            map.insert(key, val);
        }
        Ok(PdfObject::Dict(map))
    }

    fn parse_array(&mut self) -> Result<PdfObject> {
        self.expect_bytes(b"[")?;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            items.push(self.parse_object()?);
        }
        Ok(PdfObject::Array(items))
    }

    fn parse_name(&mut self) -> Result<PdfObject> {
        self.expect_bytes(b"/")?;
        let mut bytes = Vec::new();
        while let Some(b) = self.peek() {
            if is_ws(b) || is_delim(b) {
                break;
            }
            self.pos += 1;
            if b == b'#' && self.pos + 2 <= self.data.len()
                && let (Some(h1), Some(h2)) =
                    (hex_val(self.data[self.pos]), hex_val(self.data[self.pos + 1]))
                {
                    bytes.push((h1 << 4) | h2);
                    self.pos += 2;
                    continue;
                }
            bytes.push(b);
        }
        let s = String::from_utf8_lossy(&bytes).into_owned();
        Ok(PdfObject::Name(s))
    }

    fn parse_literal_string(&mut self) -> Result<PdfObject> {
        self.expect_bytes(b"(")?;
        let mut out = Vec::new();
        let mut depth = 1usize;
        while let Some(b) = self.next_byte() {
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(b')');
                }
                b'\\' => {
                    let esc = self
                        .next_byte()
                        .ok_or_else(|| PdfPortError::InvalidPdf("EOF in string escape".into()))?;
                    match esc {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'(' => out.push(b'('),
                        b')' => out.push(b')'),
                        b'\\' => out.push(b'\\'),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut val = (esc - b'0') as u32;
                            for _ in 0..2 {
                                if let Some(d @ b'0'..=b'7') = self.peek() {
                                    self.pos += 1;
                                    val = (val << 3) | ((d - b'0') as u32);
                                } else {
                                    break;
                                }
                            }
                            out.push((val & 0xFF) as u8);
                        }
                        other => out.push(other),
                    }
                }
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                    }
                    out.push(b'\n');
                }
                other => out.push(other),
            }
        }
        Ok(PdfObject::Str(out))
    }

    fn parse_hex_string(&mut self) -> Result<PdfObject> {
        self.expect_bytes(b"<")?;
        let mut nibbles = Vec::new();
        while let Some(b) = self.next_byte() {
            if b == b'>' {
                break;
            }
            if is_ws(b) {
                continue;
            }
            if let Some(v) = hex_val(b) {
                nibbles.push(v);
            }
        }
        let mut out = Vec::with_capacity(nibbles.len().div_ceil(2));
        for pair in nibbles.chunks(2) {
            let hi = pair[0];
            let lo = if pair.len() > 1 { pair[1] } else { 0 };
            out.push((hi << 4) | lo);
        }
        Ok(PdfObject::Str(out))
    }

    fn parse_number_or_ref(&mut self) -> Result<PdfObject> {
        let start = self.pos;
        let token = self.read_token();
        if !token.contains('.')
            && let Ok(n) = token.parse::<i64>() {
                // Speculatively check for `N G R`
                if n >= 0 {
                    let saved = self.pos;
                    self.skip_ws();
                    if self.peek().is_some_and(|b| b.is_ascii_digit()) {
                        let gen_tok = self.read_token();
                        if let Ok(g) = gen_tok.parse::<u16>() {
                            self.skip_ws();
                            if self.peek() == Some(b'R') {
                                let after = self.data.get(self.pos + 1).copied();
                                if after.is_none_or(|c| is_ws(c) || is_delim(c)) {
                                    self.pos += 1;
                                    return Ok(PdfObject::Ref(n as u32, g));
                                }
                            }
                        }
                    }
                    self.pos = saved;
                }
                return Ok(PdfObject::Int(n));
            }
        token
            .parse::<f64>()
            .map(PdfObject::Real)
            .map_err(|_| PdfPortError::InvalidPdf(format!("invalid number {token:?} at {start}")))
    }

    pub fn parse_int(&mut self) -> Result<i64> {
        let tok = self.read_token();
        tok.parse::<i64>()
            .map_err(|_| PdfPortError::InvalidPdf(format!("expected int, got {tok:?}")))
    }

    fn read_token(&mut self) -> String {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if is_ws(b) || is_delim(b) {
                break;
            }
            self.pos += 1;
        }
        String::from_utf8_lossy(&self.data[start..self.pos]).into_owned()
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, 0x00 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

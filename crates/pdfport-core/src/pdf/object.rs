use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum PdfObject {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(String),
    Str(Vec<u8>),
    Array(Vec<PdfObject>),
    Dict(BTreeMap<String, PdfObject>),
    Stream {
        dict: BTreeMap<String, PdfObject>,
        data: Vec<u8>,
    },
    Ref(u32, u16),
}

impl PdfObject {
    pub fn as_dict(&self) -> Option<&BTreeMap<String, PdfObject>> {
        match self {
            PdfObject::Dict(d) => Some(d),
            PdfObject::Stream { dict, .. } => Some(dict),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PdfObject]> {
        match self {
            PdfObject::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PdfObject::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PdfObject::Real(r) => Some(*r),
            PdfObject::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PdfObject::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_name(&self) -> Option<&str> {
        match self {
            PdfObject::Name(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            PdfObject::Str(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub fn as_ref(&self) -> Option<(u32, u16)> {
        match self {
            PdfObject::Ref(n, g) => Some((*n, *g)),
            _ => None,
        }
    }

    pub fn as_text_string(&self) -> Option<String> {
        self.as_bytes().map(decode_pdf_text_string)
    }

    pub fn as_stream(&self) -> Option<(&BTreeMap<String, PdfObject>, &[u8])> {
        match self {
            PdfObject::Stream { dict, data } => Some((dict, data.as_slice())),
            _ => None,
        }
    }
}

/// Decode a PDF text string (either UTF-16BE with BOM `\xFE\xFF`, UTF-8 with BOM `\xEF\xBB\xBF`, or PDFDocEncoding/Latin-1).
pub fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let utf16: Vec<u16> = bytes[2..]
            .as_chunks::<2>().0.iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&utf16)
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => bytes.iter().map(|&b| b as char).collect(),
        }
    }
}

/// Encode a string as a UTF-16BE PDF literal string with `\xFE\xFF` BOM, escaping `(`, `)`, `\`, `\r`, `\n`.
pub fn encode_pdf_utf16be_literal(s: &str) -> Vec<u8> {
    let mut raw = Vec::with_capacity(2 + s.len() * 2);
    raw.push(0xFE);
    raw.push(0xFF);
    for unit in s.encode_utf16() {
        raw.extend_from_slice(&unit.to_be_bytes());
    }
    encode_pdf_literal_bytes(&raw)
}

/// Encode raw bytes as a PDF literal string `(...)`, escaping `(`, `)`, `\`, `\r`, `\n`.
pub fn encode_pdf_literal_bytes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 2);
    out.push(b'(');
    for &b in raw {
        match b {
            b'(' => out.extend_from_slice(b"\\("),
            b')' => out.extend_from_slice(b"\\)"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(b),
        }
    }
    out.push(b')');
    out
}

/// Encode a string as a PDF `/UF` text string matching Adobe Acrobat:
/// uses PDFDocEncoding (single-byte Latin-1 for U+0000..=U+00FF printable/accented chars) when possible,
/// otherwise falls back to UTF-16BE with `\xFE\xFF` BOM.
pub fn encode_pdf_uf_string(s: &str) -> Vec<u8> {
    if let Some(doc_bytes) = try_encode_pdfdoc(s) {
        encode_pdf_literal_bytes(&doc_bytes)
    } else {
        encode_pdf_utf16be_literal(s)
    }
}

/// Encode a filename as a legacy `/F` PDF string matching Adobe Acrobat on macOS:
/// converts characters representable in MacRoman to single bytes and replaces unrepresentable
/// characters (e.g. CJK) with `.`.
pub fn encode_pdf_legacy_f_macroman(s: &str) -> Vec<u8> {
    let mut raw = Vec::with_capacity(s.len());
    for ch in s.chars() {
        raw.push(char_to_macroman(ch).unwrap_or(b'.'));
    }
    encode_pdf_literal_bytes(&raw)
}

fn try_encode_pdfdoc(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code <= 0x7E || (0xA1..=0xFF).contains(&code) && code != 0xAD {
            out.push(code as u8);
        } else {
            return None;
        }
    }
    Some(out)
}

fn char_to_macroman(ch: char) -> Option<u8> {
    let c = ch as u32;
    if c <= 0x7F {
        return Some(c as u8);
    }
    // Standard MacRoman upper table (0x80..=0xFF)
    const MACROMAN_UPPER: [char; 128] = [
        'Ä','Å','Ç','É','Ñ','Ö','Ü','á','à','â','ä','ã','å','ç','é','è',
        'ê','ë','í','ì','î','ï','ñ','ó','ò','ô','ö','õ','ú','ù','û','ü',
        '†','°','¢','£','§','•','¶','ß','®','©','™','´','¨','≠','Æ','Ø',
        '∞','±','≤','≥','¥','µ','∂','∑','∏','π','∫','ª','º','Ω','æ','ø',
        '¿','¡','¬','√','ƒ','≈','∆','«','»','…','\u{00A0}','À','Ã','Õ','Œ','œ',
        '–','—','“','”','‘','’','÷','◊','ÿ','Ÿ','⁄','€','‹','›','ﬁ','ﬂ',
        '‡','·','‚','„','‰','Â','Ê','Á','Ë','È','Í','Î','Ï','Ì','Ó','Ô',
        '\u{F8FF}','Ò','Ú','Û','Ù','ı','ˆ','˜','¯','˘','˙','˚','¸','˝','˛','ˇ',
    ];
    MACROMAN_UPPER
        .iter()
        .position(|&m| m == ch)
        .map(|i| (0x80 + i) as u8)
}

/// Encode a PDF Name `/Foo#2FBar` with `#XX` escaping for delimiters, whitespace, and non-printable bytes.
pub fn encode_pdf_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 1);
    out.push('/');
    for b in name.bytes() {
        if b <= 0x20
            || b >= 0x7f
            || matches!(
                b,
                b'#' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            )
        {
            out.push_str(&format!("#{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
    out
}

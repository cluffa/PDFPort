use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;

const COVER_TEMPLATE_JSON: &str = include_str!("../assets/cover_template.json");

#[derive(Debug, Deserialize)]
pub struct CoverStreamTemplate {
    pub offset: u32,
    pub dict: String,
    pub data_b64: String,
}

#[derive(Debug, Deserialize)]
pub struct CoverTemplate {
    pub page_dict: String,
    pub compat_js: String,
    pub cover_streams: Vec<CoverStreamTemplate>,
    pub cover_resources: Vec<String>,
    pub struct_tree: Vec<String>,
}

impl CoverTemplate {
    pub fn load() -> Self {
        serde_json::from_str(COVER_TEMPLATE_JSON).expect("embedded cover_template.json is valid")
    }

    pub fn compat_js_bytes(&self) -> Vec<u8> {
        BASE64
            .decode(&self.compat_js)
            .expect("valid base64 in cover_template.json")
    }

    pub fn stream_bytes(stream: &CoverStreamTemplate) -> Vec<u8> {
        BASE64
            .decode(&stream.data_b64)
            .expect("valid base64 in cover_template.json")
    }
}

/// Render a parameterized template string using the dynamically assigned object number bases.
pub fn render_template(
    tmpl: &str,
    part1_base: u32,
    struct_base: u32,
    pages_obj: u32,
    cover_res_base: u32,
) -> Vec<u8> {
    let bytes = tmpl.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() + 32);
    let mut i = 0;
    while i < bytes.len() {
        if i + 2 <= bytes.len() && &bytes[i..i + 2] == b"{{"
            && let Some(rel_end) = bytes[i + 2..].windows(2).position(|w| w == b"}}") {
                let token = &tmpl[i + 2..i + 2 + rel_end];
                let num = if token == "PAGES" {
                    pages_obj
                } else if let Some(rest) = token.strip_prefix("S+") {
                    struct_base + rest.parse::<u32>().unwrap()
                } else if let Some(rest) = token.strip_prefix("P+") {
                    part1_base + rest.parse::<u32>().unwrap()
                } else if let Some(rest) = token.strip_prefix("R+") {
                    cover_res_base + rest.parse::<u32>().unwrap()
                } else {
                    panic!("unknown template token: {token}");
                };
                out.extend_from_slice(num.to_string().as_bytes());
                i = i + 2 + rel_end + 2;
                continue;
            }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

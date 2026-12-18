use pdfport_core::{
    AddFileOptions, DocumentMetadata, Portfolio, PortfolioFolder, SchemaField, ViewMode,
    detect_docx_limitations, docx_to_pdf, is_convertible_docx, serialize_portfolio,
};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
struct FileSummary {
    key: String,
    name: String,
    folder_id: i64,
    description: String,
    mime_type: String,
    creation_date: String,
    mod_date: String,
    order: f64,
    size: usize,
    compressed_size: Option<usize>,
    md5_checksum: String,
}

#[derive(Serialize)]
struct PortfolioState {
    view_mode: String,
    initial_document: Option<String>,
    sort_keys: Vec<String>,
    folders: Vec<PortfolioFolder>,
    schema: Vec<SchemaField>,
    files: Vec<FileSummary>,
    metadata: DocumentMetadata,
}

#[wasm_bindgen]
pub struct WasmPortfolio {
    inner: Portfolio,
    source_bytes: Option<Vec<u8>>,
}

impl Default for WasmPortfolio {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmPortfolio {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        let mut inner = Portfolio::default();
        let now = now_pdf_date_js();
        inner.metadata.creation_date = now.clone();
        inner.metadata.mod_date = now;
        inner.metadata.document_id = format!("uuid:{}", random_uuid_v4());
        inner.metadata.instance_id = format!("uuid:{}", random_uuid_v4());
        inner.metadata.trailer_id = [random_hex_32(), random_hex_32()];
        Self {
            inner,
            source_bytes: None,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<WasmPortfolio, JsValue> {
        let inner = Portfolio::from_bytes(bytes).map_err(to_js_err)?;
        Ok(Self {
            inner,
            source_bytes: Some(bytes.to_vec()),
        })
    }

    pub fn state_json(&self) -> Result<String, JsValue> {
        let state = PortfolioState {
            view_mode: self.inner.view_mode.to_pdf_name().to_string(),
            initial_document: self.inner.initial_document.clone(),
            sort_keys: self.inner.sort_keys.clone(),
            folders: self.inner.folders.clone(),
            schema: self.inner.schema.clone(),
            files: self
                .inner
                .files
                .iter()
                .map(|f| FileSummary {
                    key: f.embedded_key(),
                    name: f.name.clone(),
                    folder_id: f.folder_id,
                    description: f.description.clone(),
                    mime_type: f.mime_type.clone(),
                    creation_date: f.creation_date.clone(),
                    mod_date: f.mod_date.clone(),
                    order: f.order,
                    size: f.data.len(),
                    compressed_size: f.compressed_size,
                    md5_checksum: f.md5_checksum.clone(),
                })
                .collect(),
            metadata: self.inner.metadata.clone(),
        };
        serde_json::to_string(&state).map_err(to_js_err)
    }

    pub fn raw_inspection_json(&self) -> Result<String, JsValue> {
        let bytes = match &self.source_bytes {
            Some(b) => b.clone(),
            None => serialize_portfolio(&self.inner).map_err(to_js_err)?,
        };
        let insp = Portfolio::inspect_bytes(&bytes).map_err(to_js_err)?;
        serde_json::to_string(&insp).map_err(to_js_err)
    }

    pub fn file_bytes(&self, key: &str) -> Result<Vec<u8>, JsValue> {
        let file = self
            .inner
            .get_file(key)
            .ok_or_else(|| JsValue::from_str(&format!("file not found: {key}")))?;
        Ok(file.data.clone())
    }

    /// Render a natively-embedded `.docx` attachment on the fly into PDF bytes for live canvas preview
    /// without altering the stored original `.docx` file inside the portfolio.
    pub fn preview_as_pdf(&self, key: &str) -> Result<Vec<u8>, JsValue> {
        let file = self
            .inner
            .get_file(key)
            .ok_or_else(|| JsValue::from_str(&format!("file not found: {key}")))?;
        if file.mime_type == "application/pdf" {
            return Ok(file.data.clone());
        }
        if is_convertible_docx(&file.name, &file.data) {
            let (_, pdf_bytes) =
                docx_to_pdf(&file.name, &file.data, &file.creation_date, &file.mod_date)
                    .map_err(to_js_err)?;
            return Ok(pdf_bytes);
        }
        Err(JsValue::from_str(&format!(
            "cannot render '{}' as PDF preview",
            file.name
        )))
    }

    /// Return JSON array of complex Word (`.docx`) layout limitation warnings for an embedded file.
    pub fn docx_warnings_json(&self, key: &str) -> Result<String, JsValue> {
        let file = self
            .inner
            .get_file(key)
            .ok_or_else(|| JsValue::from_str(&format!("file not found: {key}")))?;
        let warnings = if is_convertible_docx(&file.name, &file.data) {
            detect_docx_limitations(&file.data)
        } else {
            Vec::new()
        };
        serde_json::to_string(&warnings).map_err(to_js_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_file(
        &mut self,
        filename: &str,
        data: &[u8],
        folder_id: i32,
        description: &str,
        deduplicate_stem: bool,
        convert_images_to_pdf: Option<bool>,
        unpack_portfolios: Option<bool>,
    ) -> Result<String, JsValue> {
        let now = now_pdf_date_js();
        let convert = convert_images_to_pdf.unwrap_or(true);
        let outcome = self
            .inner
            .add_file_detailed(
                filename,
                data.to_vec(),
                AddFileOptions {
                    folder_id: folder_id as i64,
                    description: description.to_string(),
                    creation_date: Some(now.clone()),
                    mod_date: Some(now),
                    deduplicate_stem,
                    convert_images_to_pdf: convert,
                    convert_docx_to_pdf: convert,
                    unpack_portfolios: unpack_portfolios.unwrap_or(true),
                },
            )
            .map_err(to_js_err)?;
        self.touch();
        serde_json::to_string(&outcome).map_err(to_js_err)
    }

    pub fn remove_file(&mut self, key: &str) -> Result<(), JsValue> {
        self.inner.remove_file(key).map_err(to_js_err)?;
        self.touch();
        Ok(())
    }

    pub fn rename_file(&mut self, old_key: &str, new_name: &str) -> Result<(), JsValue> {
        self.inner.rename_file(old_key, new_name).map_err(to_js_err)?;
        self.touch();
        Ok(())
    }

    pub fn update_file_metadata(
        &mut self,
        key: &str,
        description: Option<String>,
        order: Option<f64>,
        folder_id: Option<i32>,
    ) -> Result<(), JsValue> {
        self.inner
            .update_file_metadata(key, description, order, folder_id.map(|id| id as i64))
            .map_err(to_js_err)?;
        self.touch();
        Ok(())
    }

    pub fn create_folder(&mut self, parent_id: i32, name: &str) -> Result<i32, JsValue> {
        let id = self
            .inner
            .create_folder(parent_id as i64, name)
            .map_err(to_js_err)?;
        self.touch();
        Ok(id as i32)
    }

    pub fn rename_folder(&mut self, folder_id: i32, new_name: &str) -> Result<(), JsValue> {
        self.inner
            .rename_folder(folder_id as i64, new_name)
            .map_err(to_js_err)?;
        self.touch();
        Ok(())
    }

    pub fn remove_folder(&mut self, folder_id: i32) -> Result<(), JsValue> {
        self.inner
            .remove_folder(folder_id as i64)
            .map_err(to_js_err)?;
        self.touch();
        Ok(())
    }

    pub fn set_view_mode(&mut self, pdf_mode: &str) {
        self.inner.view_mode = ViewMode::from_pdf_name(pdf_mode);
        self.touch();
    }

    pub fn set_initial_document(&mut self, key: Option<String>) {
        self.inner.initial_document = key;
        self.touch();
    }

    pub fn to_bytes(&mut self) -> Result<Vec<u8>, JsValue> {
        let bytes = serialize_portfolio(&self.inner).map_err(to_js_err)?;
        self.source_bytes = Some(bytes.clone());
        Ok(bytes)
    }

    fn touch(&mut self) {
        self.source_bytes = None;
        self.inner.metadata.mod_date = now_pdf_date_js();
        self.inner.metadata.instance_id = format!("uuid:{}", random_uuid_v4());
        self.inner.metadata.trailer_id[1] = random_hex_32();
    }
}

fn to_js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

fn now_pdf_date_js() -> String {
    let d = js_sys::Date::new_0();
    let y = d.get_full_year();
    let mo = d.get_month() + 1;
    let day = d.get_date();
    let h = d.get_hours();
    let mi = d.get_minutes();
    let s = d.get_seconds();
    let tz_min = -(d.get_timezone_offset() as i32);
    let sign = if tz_min >= 0 { '+' } else { '-' };
    let abs = tz_min.abs();
    let th = abs / 60;
    let tm = abs % 60;
    format!("D:{y:04}{mo:02}{day:02}{h:02}{mi:02}{s:02}{sign}{th:02}'{tm:02}'")
}

fn random_hex_32() -> String {
    let mut s = String::with_capacity(32);
    for _ in 0..8 {
        let n = (js_sys::Math::random() * 65536.0) as u16;
        s.push_str(&format!("{n:04X}"));
    }
    s
}

fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    for slot in &mut b {
        *slot = (js_sys::Math::random() * 256.0) as u8;
    }
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15]
    )
}

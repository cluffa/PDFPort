use crate::docx_to_pdf::{
    detect_docx_limitations, docx_to_pdf_with_warnings, is_convertible_docx,
};
use crate::error::{PdfPortError, Result};
use crate::image_to_pdf::{image_to_pdf, is_convertible_image};
use crate::pdf::object::{PdfObject, decode_pdf_text_string};
use crate::pdf::parser::{PdfDocument, RawObjectSummary};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    /// `/T` — Tile / Cover sheet view (Acrobat default)
    Tile,
    /// `/D` — Details list view
    Details,
    /// `/H` — Hidden collection navigator
    Hidden,
    /// `/C` — Custom navigator view
    Custom,
}

impl ViewMode {
    pub fn from_pdf_name(name: &str) -> Self {
        match name {
            "D" => ViewMode::Details,
            "H" => ViewMode::Hidden,
            "C" => ViewMode::Custom,
            _ => ViewMode::Tile,
        }
    }

    pub fn to_pdf_name(self) -> &'static str {
        match self {
            ViewMode::Tile => "T",
            ViewMode::Details => "D",
            ViewMode::Hidden => "H",
            ViewMode::Custom => "C",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaField {
    pub key: String,
    pub label: String,
    pub subtype: String,
    pub order: i64,
    pub editable: Option<bool>,
    pub visible: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioFolder {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub description: Option<String>,
    pub creation_date: Option<String>,
    pub mod_date: Option<String>,
    /// Optional `/CI /adobe:Order` on a folder node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<f64>,
    /// Optional `/Free [next_id, max_id]` range on the root folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_ids: Option<[i64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThumbnailImage {
    pub width: u32,
    pub height: u32,
    pub bits_per_component: u8,
    pub color_space: String,
    #[serde(skip)]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CollectionValue {
    Text(String),
    Number(f64),
    Date(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioFile {
    /// Embedded file display filename (from `/UF`, without any `<folder_id>` prefix).
    pub name: String,
    /// Exact key string in `/Names -> /EmbeddedFiles` if distinct from `name` (e.g. macOS NFD vs NFC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_tree_key: Option<String>,
    /// Folder ID (`0` = root folder).
    pub folder_id: i64,
    /// Optional `/Desc` string.
    pub description: String,
    /// MIME subtype (e.g. `application/pdf`, `image/png`, `image/jpeg`).
    pub mime_type: String,
    /// PDF date string `D:YYYYMMDDHHmmSS-05'00'` for `/Params /CreationDate`.
    pub creation_date: String,
    /// PDF date string `D:YYYYMMDDHHmmSS-05'00'` for `/Params /ModDate`.
    pub mod_date: String,
    /// `/CI /adobe:Order` value (e.g., `0.0`, `1.0`, ...).
    pub order: f64,
    /// Whether the `/Filespec` has a `/CI` Collection Item dictionary.
    #[serde(default = "default_true")]
    pub has_ci: bool,
    /// Additional `/CI` custom schema fields.
    pub custom_fields: BTreeMap<String, CollectionValue>,
    /// Optional `/Filespec /Thumb` preview image stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<ThumbnailImage>,
    /// Uncompressed file bytes.
    #[serde(skip)]
    pub data: Vec<u8>,
    /// Compressed length in PDF if loaded from an existing file.
    pub compressed_size: Option<usize>,
    /// Uppercase hex MD5 checksum of uncompressed `data`.
    pub md5_checksum: String,
}

impl PortfolioFile {
    /// Compute the Adobe ExtensionLevel 3 EmbeddedFiles key: `<folder_id>name` for subfolders, or `name` for root (`0`).
    pub fn embedded_key(&self) -> String {
        if let Some(ref raw_key) = self.name_tree_key {
            return raw_key.clone();
        }
        if self.folder_id > 0 {
            format!("<{}>{}", self.folder_id, self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn recompute_checksum(&mut self) {
        self.md5_checksum = compute_md5_hex(&self.data);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentMetadata {
    pub creation_date: String,
    pub mod_date: String,
    pub creator: String,
    pub producer: String,
    pub document_id: String,
    pub instance_id: String,
    pub trailer_id: [String; 2],
}

impl Default for DocumentMetadata {
    fn default() -> Self {
        Self {
            creation_date: "D:20261217120000-05'00'".into(),
            mod_date: "D:20261217120000-05'00'".into(),
            creator: "Adobe Acrobat 26.3.22210".into(),
            producer: "Adobe Acrobat 26.3.22210".into(),
            document_id: "uuid:00000000-0000-4000-8000-000000000001".into(),
            instance_id: "uuid:00000000-0000-4000-8000-000000000002".into(),
            trailer_id: [
                "00000000000000000000000000000001".into(),
                "00000000000000000000000000000002".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portfolio {
    pub view_mode: ViewMode,
    /// Initial document key (`/Collection /D`).
    pub initial_document: Option<String>,
    /// Sort keys (`/Collection /Sort /S`).
    pub sort_keys: Vec<String>,
    /// Optional ascending flags (`/Collection /Sort /A`).
    pub sort_ascending: Option<Vec<bool>>,
    /// Reorder field (`/Collection /Reorder`, default `adobe:Order`).
    pub reorder_field: Option<String>,
    pub folders: Vec<PortfolioFolder>,
    pub schema: Vec<SchemaField>,
    pub files: Vec<PortfolioFile>,
    pub metadata: DocumentMetadata,
    /// Optional `/Catalog /Extensions /ADBE /ExtensionLevel` (e.g. `Some(3)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adbe_extension_level: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortfolioInspection {
    pub pdf_version: String,
    pub file_size: usize,
    pub is_linearized: bool,
    pub object_count: usize,
    pub portfolio: Portfolio,
    pub raw_objects: Vec<RawObjectSummary>,
}

impl Default for Portfolio {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Tile,
            initial_document: None,
            sort_keys: vec!["adobe:Order".into(), "FileName".into()],
            sort_ascending: None,
            reorder_field: Some("adobe:Order".into()),
            folders: vec![PortfolioFolder {
                id: 0,
                name: String::new(),
                parent_id: None,
                description: None,
                creation_date: None,
                mod_date: None,
                order: None,
                free_ids: None,
            }],
            schema: default_acrobat_schema(),
            files: Vec::new(),
            metadata: DocumentMetadata::default(),
            adbe_extension_level: None,
        }
    }
}

pub fn default_acrobat_schema() -> Vec<SchemaField> {
    vec![
        SchemaField {
            key: "AFRelationship".into(),
            label: "Relationship".into(),
            subtype: "AFRelationship".into(),
            order: 6,
            editable: None,
            visible: None,
        },
        SchemaField {
            key: "CompressedSize".into(),
            label: "Compressed size".into(),
            subtype: "CompressedSize".into(),
            order: 7,
            editable: None,
            visible: Some(false),
        },
        SchemaField {
            key: "CreationDate".into(),
            label: "Created".into(),
            subtype: "CreationDate".into(),
            order: 4,
            editable: None,
            visible: Some(false),
        },
        SchemaField {
            key: "Description".into(),
            label: "Description".into(),
            subtype: "Desc".into(),
            order: 1,
            editable: Some(true),
            visible: None,
        },
        SchemaField {
            key: "FileName".into(),
            label: "Name".into(),
            subtype: "F".into(),
            order: 0,
            editable: Some(true),
            visible: None,
        },
        SchemaField {
            key: "ModDate".into(),
            label: "Modified".into(),
            subtype: "ModDate".into(),
            order: 2,
            editable: None,
            visible: None,
        },
        SchemaField {
            key: "Size".into(),
            label: "Size".into(),
            subtype: "Size".into(),
            order: 3,
            editable: None,
            visible: None,
        },
        SchemaField {
            key: "adobe:Order".into(),
            label: "Order".into(),
            subtype: "N".into(),
            order: 5,
            editable: None,
            visible: None,
        },
    ]
}

#[derive(Debug, Clone)]
pub struct AddFileOptions {
    pub folder_id: i64,
    pub description: String,
    pub creation_date: Option<String>,
    pub mod_date: Option<String>,
    pub deduplicate_stem: bool,
    /// Convert supported raster images (JPG/PNG/GIF/BMP/TIFF/WebP) to PDF on add. Default: `true`.
    pub convert_images_to_pdf: bool,
    /// Convert Microsoft Word `.docx` files to PDF on add. Default: `true`.
    pub convert_docx_to_pdf: bool,
    /// If the added `.pdf` is itself a PDF Portfolio, automatically extract and add its files/folders
    /// into `folder_id` instead of nesting the portfolio file. Default: `true`.
    pub unpack_portfolios: bool,
}

impl Default for AddFileOptions {
    fn default() -> Self {
        Self {
            folder_id: 0,
            description: String::new(),
            creation_date: None,
            mod_date: None,
            deduplicate_stem: true,
            convert_images_to_pdf: true,
            convert_docx_to_pdf: true,
            unpack_portfolios: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddOutcome {
    pub added_names: Vec<String>,
    pub unpacked_portfolio: bool,
    pub converted_images: usize,
    pub converted_docx: usize,
    #[serde(default)]
    pub docx_warnings: Vec<String>,
}

impl Portfolio {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let doc = PdfDocument::parse(data)?;
        Self::from_document(&doc)
    }

    pub fn inspect_bytes(data: &[u8]) -> Result<PortfolioInspection> {
        let doc = PdfDocument::parse(data)?;
        let portfolio = Self::from_document(&doc)?;
        let is_linearized = doc
            .objects
            .values()
            .any(|o| o.as_dict().is_some_and(|d| d.contains_key("Linearized")));
        Ok(PortfolioInspection {
            pdf_version: doc.version.clone(),
            file_size: data.len(),
            is_linearized,
            object_count: doc.objects.len(),
            portfolio,
            raw_objects: doc.raw_object_summaries(),
        })
    }

    pub fn from_document(doc: &PdfDocument) -> Result<Self> {
        let root = doc.root_dict()?;
        let coll_obj = root.get("Collection").ok_or(PdfPortError::NotAPortfolio)?;
        let coll = doc.resolve_dict(coll_obj)?;

        let adbe_extension_level = root
            .get("Extensions")
            .and_then(|e| doc.resolve_dict(e).ok())
            .and_then(|d| d.get("ADBE"))
            .and_then(|a| doc.resolve_dict(a).ok())
            .and_then(|d| d.get("ExtensionLevel"))
            .and_then(|v| v.as_int());

        let view_mode = coll
            .get("View")
            .and_then(|v| v.as_name())
            .map(ViewMode::from_pdf_name)
            .unwrap_or(ViewMode::Tile);

        let initial_document = coll.get("D").and_then(|v| v.as_text_string());

        let reorder_field = coll
            .get("Reorder")
            .and_then(|v| doc.resolve(v).ok())
            .and_then(|v| v.as_name())
            .map(|s| s.to_string());

        let mut sort_keys = Vec::new();
        let mut sort_ascending = None;
        if let Some(sort_obj) = coll.get("Sort")
            && let Ok(sort_dict) = doc.resolve_dict(sort_obj) {
                if let Some(s) = sort_dict.get("S") {
                    match doc.resolve(s) {
                        Ok(PdfObject::Name(n)) => sort_keys.push(n.clone()),
                        Ok(PdfObject::Array(arr)) => {
                            for item in arr {
                                if let Some(n) = item.as_name() {
                                    sort_keys.push(n.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(a) = sort_dict.get("A") {
                    match doc.resolve(a) {
                        Ok(PdfObject::Bool(b)) => sort_ascending = Some(vec![*b]),
                        Ok(PdfObject::Array(arr)) => {
                            sort_ascending = Some(
                                arr.iter()
                                    .map(|x| x.as_bool().unwrap_or(true))
                                    .collect(),
                            );
                        }
                        _ => {}
                    }
                }
            }
        if sort_keys.is_empty() {
            sort_keys = vec!["adobe:Order".into(), "FileName".into()];
        }

        // Parse `/Schema`
        let mut schema = Vec::new();
        if let Some(schema_obj) = coll.get("Schema")
            && let Ok(schema_dict) = doc.resolve_dict(schema_obj) {
                for (key, field_ref) in schema_dict {
                    if key == "Type" {
                        continue;
                    }
                    if let Ok(fd) = doc.resolve_dict(field_ref) {
                        let label = fd
                            .get("N")
                            .and_then(|v| v.as_text_string())
                            .unwrap_or_else(|| key.clone());
                        let subtype = fd
                            .get("Subtype")
                            .and_then(|v| v.as_name())
                            .unwrap_or("S")
                            .to_string();
                        let order = fd.get("O").and_then(|v| v.as_int()).unwrap_or(0);
                        let editable = fd.get("E").and_then(|v| v.as_bool());
                        let visible = fd.get("V").and_then(|v| v.as_bool());
                        schema.push(SchemaField {
                            key: key.clone(),
                            label,
                            subtype,
                            order,
                            editable,
                            visible,
                        });
                    }
                }
            }
        if schema.is_empty() {
            schema = default_acrobat_schema();
        }

        // Parse `/Folders` tree
        let mut folders = Vec::new();
        if let Some(folders_obj) = coll.get("Folders") {
            parse_folder_tree(doc, folders_obj, None, &mut folders);
        }
        if folders.is_empty() {
            folders.push(PortfolioFolder {
                id: 0,
                name: String::new(),
                parent_id: None,
                description: None,
                creation_date: None,
                mod_date: None,
                order: None,
                free_ids: None,
            });
        }

        // Parse `/Names -> /EmbeddedFiles`
        let mut files = Vec::new();
        if let Some(names_obj) = root.get("Names")
            && let Ok(names_dict) = doc.resolve_dict(names_obj)
                && let Some(ef_tree) = names_dict.get("EmbeddedFiles") {
                    let mut pairs = Vec::new();
                    collect_name_tree(doc, ef_tree, &mut pairs);
                    for (idx, (key_name, fspec_obj)) in pairs.into_iter().enumerate() {
                        if let Ok(fspec) = doc.resolve_dict(&fspec_obj) {
                            let uf = fspec
                                .get("UF")
                                .and_then(|v| v.as_text_string())
                                .or_else(|| fspec.get("F").and_then(|v| v.as_text_string()))
                                .unwrap_or_else(|| key_name.clone());
                            let (folder_id, clean_name) = split_folder_prefix(&key_name, &uf);
                            let expected_key = if folder_id > 0 {
                                format!("<{folder_id}>{clean_name}")
                            } else {
                                clean_name.clone()
                            };
                            let name_tree_key = if key_name != expected_key {
                                Some(key_name.clone())
                            } else {
                                None
                            };
                            let description = fspec
                                .get("Desc")
                                .and_then(|v| v.as_text_string())
                                .unwrap_or_default();

                            let mut order = idx as f64;
                            let mut has_ci = false;
                            let mut custom_fields = BTreeMap::new();
                            if let Some(ci_obj) = fspec.get("CI")
                                && let Ok(ci_dict) = doc.resolve_dict(ci_obj) {
                                    has_ci = true;
                                    for (ck, cv) in ci_dict {
                                        if ck == "Type" {
                                            continue;
                                        }
                                        if ck == "adobe:Order" {
                                            if let Some(ord) = cv.as_f64() {
                                                order = ord;
                                            }
                                        } else if let Some(val) = pdf_to_collection_value(cv) {
                                            custom_fields.insert(ck.clone(), val);
                                        }
                                    }
                                }

                            let thumbnail = fspec
                                .get("Thumb")
                                .and_then(|t| doc.resolve(t).ok())
                                .and_then(|obj| {
                                    let (td, _) = obj.as_stream()?;
                                    let width = td.get("Width")?.as_int()? as u32;
                                    let height = td.get("Height")?.as_int()? as u32;
                                    let bpc = td.get("BitsPerComponent")?.as_int()? as u8;
                                    let cs = td
                                        .get("ColorSpace")
                                        .and_then(|v| v.as_name())
                                        .unwrap_or("DeviceRGB")
                                        .to_string();
                                    let decoded = doc.decode_stream(obj).ok()?;
                                    Some(ThumbnailImage {
                                        width,
                                        height,
                                        bits_per_component: bpc,
                                        color_space: cs,
                                        data: decoded,
                                    })
                                });

                            let mut file_bytes = Vec::new();
                            let mut compressed_size = None;
                            let mut mime_type = guess_mime_type(&clean_name).to_string();
                            let mut creation_date = "D:20261217120000-05'00'".to_string();
                            let mut mod_date = "D:20261217120000-05'00'".to_string();
                            let mut md5_checksum = String::new();

                            if let Some(ef_obj) = fspec.get("EF")
                                && let Ok(ef_dict) = doc.resolve_dict(ef_obj)
                                    && let Some(stream_ref) =
                                        ef_dict.get("UF").or_else(|| ef_dict.get("F"))
                                        && let Ok(stream_obj) = doc.resolve(stream_ref)
                                            && let Some((sdict, raw_stream)) =
                                                stream_obj.as_stream()
                                            {
                                                compressed_size = Some(raw_stream.len());
                                                if let Some(st) =
                                                    sdict.get("Subtype").and_then(|v| v.as_name())
                                                {
                                                    mime_type = st.to_string();
                                                }
                                                if let Some(params) = sdict
                                                    .get("Params")
                                                    .and_then(|p| doc.resolve_dict(p).ok())
                                                {
                                                    if let Some(cd) = params
                                                        .get("CreationDate")
                                                        .and_then(|v| v.as_text_string())
                                                    {
                                                        creation_date = cd;
                                                    }
                                                    if let Some(md) = params
                                                        .get("ModDate")
                                                        .and_then(|v| v.as_text_string())
                                                    {
                                                        mod_date = md;
                                                    }
                                                    if let Some(cs) = params
                                                        .get("CheckSum")
                                                        .and_then(|v| v.as_bytes())
                                                    {
                                                        md5_checksum = bytes_to_upper_hex(cs);
                                                    }
                                                }
                                                file_bytes = doc.decode_stream(stream_obj)?;
                                            }

                            if md5_checksum.is_empty() {
                                md5_checksum = compute_md5_hex(&file_bytes);
                            }

                            files.push(PortfolioFile {
                                name: clean_name,
                                name_tree_key,
                                folder_id,
                                description,
                                mime_type,
                                creation_date,
                                mod_date,
                                order,
                                has_ci,
                                custom_fields,
                                thumbnail,
                                data: file_bytes,
                                compressed_size,
                                md5_checksum,
                            });
                        }
                    }
                }

        // Extract Document Info + XMP + Trailer /ID
        let mut metadata = DocumentMetadata::default();
        if let Some(info_ref) = doc.trailer.get("Info")
            && let Ok(info) = doc.resolve_dict(info_ref) {
                if let Some(v) = info.get("CreationDate").and_then(|o| o.as_text_string()) {
                    metadata.creation_date = v;
                }
                if let Some(v) = info.get("ModDate").and_then(|o| o.as_text_string()) {
                    metadata.mod_date = v;
                }
                if let Some(v) = info.get("Creator").and_then(|o| o.as_text_string()) {
                    metadata.creator = v;
                }
                if let Some(v) = info.get("Producer").and_then(|o| o.as_text_string()) {
                    metadata.producer = v;
                }
            }
        if let Some(PdfObject::Array(ids)) = doc.trailer.get("ID")
            && ids.len() >= 2
                && let (Some(b0), Some(b1)) = (ids[0].as_bytes(), ids[1].as_bytes()) {
                    metadata.trailer_id = [bytes_to_upper_hex(b0), bytes_to_upper_hex(b1)];
                }
        if let Some(meta_ref) = root.get("Metadata")
            && let Ok(xmp_bytes) = doc.decode_stream(meta_ref)
                && let Ok(xmp) = std::str::from_utf8(&xmp_bytes) {
                    if let Some(v) = extract_xml_tag(xmp, "xmpMM:DocumentID") {
                        metadata.document_id = v;
                    }
                    if let Some(v) = extract_xml_tag(xmp, "xmpMM:InstanceID") {
                        metadata.instance_id = v;
                    }
                }

        Ok(Self {
            view_mode,
            initial_document,
            sort_keys,
            sort_ascending,
            reorder_field,
            folders,
            schema,
            files,
            metadata,
            adbe_extension_level,
        })
    }

    // --- Container Editor Operations ---

    /// Add a file using `AddFileOptions`, returning full details including whether an incoming
    /// PDF Portfolio was unpacked into its component files/folders.
    pub fn add_file_detailed(
        &mut self,
        filename: impl Into<String>,
        data: Vec<u8>,
        opts: AddFileOptions,
    ) -> Result<AddOutcome> {
        if !self.folders.iter().any(|f| f.id == opts.folder_id) {
            return Err(PdfPortError::FolderNotFound(opts.folder_id));
        }

        let raw_name = filename.into();
        if opts.unpack_portfolios && data.starts_with(b"%PDF-")
            && let Ok(incoming) = Self::from_bytes(&data)
        {
            let (added_names, converted_images, converted_docx, docx_warnings) =
                self.merge_portfolio_with_conversions(
                    &incoming,
                    opts.folder_id,
                    None,
                    opts.convert_images_to_pdf,
                    opts.convert_docx_to_pdf,
                )?;
            return Ok(AddOutcome {
                added_names,
                unpacked_portfolio: true,
                converted_images,
                converted_docx,
                docx_warnings,
            });
        }

        let cdate = opts
            .creation_date
            .unwrap_or_else(|| self.metadata.mod_date.clone());
        let mdate = opts.mod_date.unwrap_or_else(|| cdate.clone());

        let mut converted_images = 0usize;
        let mut converted_docx = 0usize;
        let mut docx_warnings = Vec::new();
        let (effective_name, effective_data) =
            if opts.convert_images_to_pdf && is_convertible_image(&raw_name, &data) {
                converted_images = 1;
                image_to_pdf(&raw_name, &data, &cdate, &mdate)?
            } else if opts.convert_docx_to_pdf && is_convertible_docx(&raw_name, &data) {
                converted_docx = 1;
                let (pdf_name, pdf_bytes, warns) =
                    docx_to_pdf_with_warnings(&raw_name, &data, &cdate, &mdate)?;
                docx_warnings = warns;
                (pdf_name, pdf_bytes)
            } else {
                if is_convertible_docx(&raw_name, &data) {
                    docx_warnings = detect_docx_limitations(&data);
                }
                (raw_name, data)
            };

        let final_name =
            self.make_unique_name(&effective_name, opts.folder_id, opts.deduplicate_stem);
        let mime_type = guess_mime_type(&final_name).to_string();
        let next_order = self
            .files
            .iter()
            .map(|f| f.order)
            .fold(-1.0_f64, f64::max)
            + 1.0;
        let md5_checksum = compute_md5_hex(&effective_data);

        let file = PortfolioFile {
            name: final_name.clone(),
            name_tree_key: None,
            folder_id: opts.folder_id,
            description: opts.description,
            mime_type,
            creation_date: cdate,
            mod_date: mdate,
            order: next_order,
            has_ci: true,
            custom_fields: BTreeMap::new(),
            thumbnail: None,
            data: effective_data,
            compressed_size: None,
            md5_checksum,
        };
        let key = file.embedded_key();
        self.files.push(file);
        if self.initial_document.is_none() {
            self.initial_document = Some(key);
        }
        Ok(AddOutcome {
            added_names: vec![final_name],
            unpacked_portfolio: false,
            converted_images,
            converted_docx,
            docx_warnings,
        })
    }

    /// Add a file using `AddFileOptions` (by default, unpacks incoming portfolios and converts images to PDF).
    pub fn add_file_with_options(
        &mut self,
        filename: impl Into<String>,
        data: Vec<u8>,
        opts: AddFileOptions,
    ) -> Result<String> {
        let outcome = self.add_file_detailed(filename, data, opts)?;
        Ok(outcome.added_names.into_iter().next().unwrap_or_default())
    }

    /// Add a file verbatim without unpacking portfolios or converting images.
    #[allow(clippy::too_many_arguments)]
    pub fn add_file(
        &mut self,
        filename: impl Into<String>,
        data: Vec<u8>,
        folder_id: i64,
        description: impl Into<String>,
        creation_date: Option<String>,
        mod_date: Option<String>,
        deduplicate_stem: bool,
    ) -> Result<String> {
        self.add_file_with_options(
            filename,
            data,
            AddFileOptions {
                folder_id,
                description: description.into(),
                creation_date,
                mod_date,
                deduplicate_stem,
                convert_images_to_pdf: false,
                convert_docx_to_pdf: false,
                unpack_portfolios: false,
            },
        )
    }

    fn make_unique_name(&self, raw_name: &str, folder_id: i64, deduplicate_stem: bool) -> String {
        let (stem, ext) = split_stem_ext(raw_name);
        let exists = |cand: &str| -> bool {
            let (c_stem, _) = split_stem_ext(cand);
            self.files.iter().any(|f| {
                f.folder_id == folder_id
                    && (f.name.eq_ignore_ascii_case(cand)
                        || (deduplicate_stem
                            && split_stem_ext(&f.name).0.eq_ignore_ascii_case(c_stem)))
            })
        };
        if !exists(raw_name) {
            return raw_name.to_string();
        }
        for i in 1..10_000 {
            let cand = if ext.is_empty() {
                format!("{stem}_{i}")
            } else {
                format!("{stem}_{i}.{ext}")
            };
            if !exists(&cand) {
                return cand;
            }
        }
        format!("{raw_name}_copy")
    }

    pub fn remove_file(&mut self, name_or_key: &str) -> Result<PortfolioFile> {
        let pos = self
            .files
            .iter()
            .position(|f| f.embedded_key() == name_or_key || f.name == name_or_key)
            .ok_or_else(|| PdfPortError::FileNotFound(name_or_key.to_string()))?;
        let removed = self.files.remove(pos);
        if self.initial_document.as_deref() == Some(&removed.embedded_key()) {
            self.initial_document = self.files.first().map(|f| f.embedded_key());
        }
        Ok(removed)
    }

    pub fn rename_file(&mut self, old_key: &str, new_name: impl Into<String>) -> Result<()> {
        let new_name = new_name.into();
        if new_name.trim().is_empty() {
            return Err(PdfPortError::InvalidArgument("filename cannot be empty".into()));
        }
        let pos = self
            .files
            .iter()
            .position(|f| f.embedded_key() == old_key || f.name == old_key)
            .ok_or_else(|| PdfPortError::FileNotFound(old_key.to_string()))?;
        let old_embedded = self.files[pos].embedded_key();
        self.files[pos].name = new_name.clone();
        self.files[pos].name_tree_key = None;
        self.files[pos].mime_type = guess_mime_type(&new_name).to_string();
        let new_embedded = self.files[pos].embedded_key();
        if self.initial_document.as_deref() == Some(&old_embedded) {
            self.initial_document = Some(new_embedded);
        }
        Ok(())
    }

    pub fn update_file_metadata(
        &mut self,
        key: &str,
        description: Option<String>,
        order: Option<f64>,
        folder_id: Option<i64>,
    ) -> Result<()> {
        if let Some(fid) = folder_id
            && !self.folders.iter().any(|f| f.id == fid) {
                return Err(PdfPortError::FolderNotFound(fid));
            }
        let pos = self
            .files
            .iter()
            .position(|f| f.embedded_key() == key || f.name == key)
            .ok_or_else(|| PdfPortError::FileNotFound(key.to_string()))?;
        let old_embedded = self.files[pos].embedded_key();
        if let Some(d) = description {
            self.files[pos].description = d;
        }
        if let Some(o) = order {
            self.files[pos].order = o;
            self.files[pos].has_ci = true;
        }
        if let Some(fid) = folder_id {
            self.files[pos].folder_id = fid;
            self.files[pos].name_tree_key = None;
        }
        let new_embedded = self.files[pos].embedded_key();
        if self.initial_document.as_deref() == Some(&old_embedded) {
            self.initial_document = Some(new_embedded);
        }
        Ok(())
    }

    pub fn create_folder(&mut self, parent_id: i64, name: impl Into<String>) -> Result<i64> {
        if !self.folders.iter().any(|f| f.id == parent_id) {
            return Err(PdfPortError::FolderNotFound(parent_id));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PdfPortError::InvalidArgument("folder name cannot be empty".into()));
        }
        let next_id = self.folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        self.folders.push(PortfolioFolder {
            id: next_id,
            name,
            parent_id: Some(parent_id),
            description: None,
            creation_date: Some(self.metadata.mod_date.clone()),
            mod_date: Some(self.metadata.mod_date.clone()),
            order: None,
            free_ids: None,
        });
        Ok(next_id)
    }

    pub fn rename_folder(&mut self, folder_id: i64, new_name: impl Into<String>) -> Result<()> {
        if folder_id == 0 {
            return Err(PdfPortError::InvalidArgument("cannot rename root folder".into()));
        }
        let folder = self
            .folders
            .iter_mut()
            .find(|f| f.id == folder_id)
            .ok_or(PdfPortError::FolderNotFound(folder_id))?;
        folder.name = new_name.into();
        Ok(())
    }

    pub fn remove_folder(&mut self, folder_id: i64) -> Result<()> {
        if folder_id == 0 {
            return Err(PdfPortError::InvalidArgument("cannot delete root folder".into()));
        }
        if !self.folders.iter().any(|f| f.id == folder_id) {
            return Err(PdfPortError::FolderNotFound(folder_id));
        }
        // Collect folder + all descendants
        let mut to_remove = vec![folder_id];
        let mut idx = 0;
        while idx < to_remove.len() {
            let cur = to_remove[idx];
            idx += 1;
            for f in &self.folders {
                if f.parent_id == Some(cur) && !to_remove.contains(&f.id) {
                    to_remove.push(f.id);
                }
            }
        }
        self.folders.retain(|f| !to_remove.contains(&f.id));
        self.files.retain(|f| !to_remove.contains(&f.folder_id));
        if let Some(ref init) = self.initial_document
            && !self.files.iter().any(|f| f.embedded_key() == *init) {
                self.initial_document = self.files.first().map(|f| f.embedded_key());
            }
        Ok(())
    }

    pub fn get_file(&self, key_or_name: &str) -> Option<&PortfolioFile> {
        self.files
            .iter()
            .find(|f| f.embedded_key() == key_or_name || f.name == key_or_name)
    }

    /// Returns `true` if `data` parses as a PDF Portfolio (has a `/Collection` dictionary).
    pub fn is_portfolio_bytes(data: &[u8]) -> bool {
        data.starts_with(b"%PDF-") && Self::from_bytes(data).is_ok()
    }

    /// Merge another `Portfolio` (its files and nested folder tree) into `target_folder_id`.
    ///
    /// If `wrap_folder_name` is `Some(name)`, creates a new subfolder under `target_folder_id`
    /// and places the imported portfolio's root contents inside it; otherwise merges directly
    /// into `target_folder_id`. Returns the number of imported files.
    pub fn merge_portfolio(
        &mut self,
        other: &Portfolio,
        target_folder_id: i64,
        wrap_folder_name: Option<&str>,
    ) -> Result<usize> {
        let (names, _) =
            self.merge_portfolio_with_options(other, target_folder_id, wrap_folder_name, false)?;
        Ok(names.len())
    }

    /// Merge another `Portfolio` into `target_folder_id`, optionally converting embedded images to PDF.
    /// Returns `(added_filenames, converted_image_count)`.
    pub fn merge_portfolio_with_options(
        &mut self,
        other: &Portfolio,
        target_folder_id: i64,
        wrap_folder_name: Option<&str>,
        convert_images_to_pdf: bool,
    ) -> Result<(Vec<String>, usize)> {
        let (names, imgs, _, _) = self.merge_portfolio_with_conversions(
            other,
            target_folder_id,
            wrap_folder_name,
            convert_images_to_pdf,
            false,
        )?;
        Ok((names, imgs))
    }

    /// Merge another `Portfolio` into `target_folder_id`, optionally converting embedded images
    /// and Word `.docx` files to PDF. Returns `(added_filenames, converted_image_count, converted_docx_count, docx_warnings)`.
    pub fn merge_portfolio_with_conversions(
        &mut self,
        other: &Portfolio,
        target_folder_id: i64,
        wrap_folder_name: Option<&str>,
        convert_images_to_pdf: bool,
        convert_docx_to_pdf: bool,
    ) -> Result<(Vec<String>, usize, usize, Vec<String>)> {
        if !self.folders.iter().any(|f| f.id == target_folder_id) {
            return Err(PdfPortError::FolderNotFound(target_folder_id));
        }

        let import_root_id = match wrap_folder_name {
            Some(name) if !name.trim().is_empty() => {
                self.create_folder(target_folder_id, name.trim())?
            }
            _ => target_folder_id,
        };

        // Remap all non-root folders from `other` in BFS order so parents always exist first.
        let mut id_map: BTreeMap<i64, i64> = BTreeMap::new();
        id_map.insert(0, import_root_id);

        let mut queue = vec![0i64];
        let mut qi = 0;
        while qi < queue.len() {
            let old_parent = queue[qi];
            qi += 1;
            let new_parent = id_map[&old_parent];
            for f in &other.folders {
                if f.parent_id == Some(old_parent) && !id_map.contains_key(&f.id) {
                    let created_id = self.create_folder(new_parent, &f.name)?;
                    if let Some(created) = self.folders.iter_mut().find(|x| x.id == created_id) {
                        created.description = f.description.clone();
                        if f.creation_date.is_some() {
                            created.creation_date = f.creation_date.clone();
                        }
                        if f.mod_date.is_some() {
                            created.mod_date = f.mod_date.clone();
                        }
                    }
                    id_map.insert(f.id, created_id);
                    queue.push(f.id);
                }
            }
        }

        // Copy files in display order into their remapped folders, preserving metadata & thumbnails.
        let mut ordered: Vec<&PortfolioFile> = other.files.iter().collect();
        ordered.sort_by(|a, b| {
            a.order
                .partial_cmp(&b.order)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name.cmp(&b.name))
        });

        let mut next_order = self
            .files
            .iter()
            .map(|f| f.order)
            .fold(-1.0_f64, f64::max)
            + 1.0;

        let mut added_names = Vec::with_capacity(ordered.len());
        let mut converted_images = 0usize;
        let mut converted_docx = 0usize;
        let mut docx_warnings = Vec::new();
        for f in ordered {
            let dest_folder = *id_map.get(&f.folder_id).unwrap_or(&import_root_id);
            let mut cloned = f.clone();
            if convert_images_to_pdf && is_convertible_image(&f.name, &f.data) {
                let (pdf_name, pdf_bytes) =
                    image_to_pdf(&f.name, &f.data, &f.creation_date, &f.mod_date)?;
                cloned.name = self.make_unique_name(&pdf_name, dest_folder, true);
                cloned.mime_type = "application/pdf".into();
                cloned.md5_checksum = compute_md5_hex(&pdf_bytes);
                cloned.data = pdf_bytes;
                cloned.compressed_size = None;
                cloned.thumbnail = None;
                converted_images += 1;
            } else if convert_docx_to_pdf && is_convertible_docx(&f.name, &f.data) {
                let (pdf_name, pdf_bytes, warns) =
                    docx_to_pdf_with_warnings(&f.name, &f.data, &f.creation_date, &f.mod_date)?;
                cloned.name = self.make_unique_name(&pdf_name, dest_folder, true);
                cloned.mime_type = "application/pdf".into();
                cloned.md5_checksum = compute_md5_hex(&pdf_bytes);
                cloned.data = pdf_bytes;
                cloned.compressed_size = None;
                cloned.thumbnail = None;
                converted_docx += 1;
                for w in warns {
                    if !docx_warnings.contains(&w) {
                        docx_warnings.push(w);
                    }
                }
            } else {
                cloned.name = self.make_unique_name(&f.name, dest_folder, true);
            }
            cloned.name_tree_key = None;
            cloned.folder_id = dest_folder;
            cloned.order = next_order;
            cloned.has_ci = true;
            next_order += 1.0;
            let key = cloned.embedded_key();
            added_names.push(cloned.name.clone());
            self.files.push(cloned);
            if self.initial_document.is_none() {
                self.initial_document = Some(key);
            }
        }

        Ok((added_names, converted_images, converted_docx, docx_warnings))
    }
}

fn parse_folder_tree(
    doc: &PdfDocument,
    folder_ref: &PdfObject,
    parent_id: Option<i64>,
    out: &mut Vec<PortfolioFolder>,
) {
    let mut cur = Some(folder_ref.clone());
    while let Some(obj_ref) = cur {
        let Ok(d) = doc.resolve_dict(&obj_ref) else {
            break;
        };
        let id = d.get("ID").and_then(|v| v.as_int()).unwrap_or(0);
        let name = d
            .get("Name")
            .and_then(|v| v.as_text_string())
            .unwrap_or_default();
        let description = d.get("Desc").and_then(|v| v.as_text_string());
        let creation_date = d.get("CreationDate").and_then(|v| v.as_text_string());
        let mod_date = d.get("ModDate").and_then(|v| v.as_text_string());
        let order = d
            .get("CI")
            .and_then(|ci| doc.resolve_dict(ci).ok())
            .and_then(|cid| cid.get("adobe:Order"))
            .and_then(|v| v.as_f64());
        let free_ids = d.get("Free").and_then(|v| v.as_array()).and_then(|arr| {
            if arr.len() >= 2 {
                Some([arr[0].as_int()?, arr[1].as_int()?])
            } else {
                None
            }
        });

        if !out.iter().any(|f| f.id == id) {
            out.push(PortfolioFolder {
                id,
                name,
                parent_id,
                description,
                creation_date,
                mod_date,
                order,
                free_ids,
            });
        }
        if let Some(child) = d.get("Child") {
            parse_folder_tree(doc, child, Some(id), out);
        }
        cur = d.get("Next").cloned();
    }
}

fn collect_name_tree(
    doc: &PdfDocument,
    node_ref: &PdfObject,
    out: &mut Vec<(String, PdfObject)>,
) {
    let Ok(d) = doc.resolve_dict(node_ref) else {
        return;
    };
    if let Some(names) = d.get("Names").and_then(|v| doc.resolve(v).ok())
        && let Some(arr) = names.as_array() {
            for pair in arr.as_chunks::<2>().0 {
                let name = pair[0]
                    .as_bytes()
                    .map(decode_pdf_text_string)
                    .unwrap_or_default();
                out.push((name, pair[1].clone()));
            }
        }
    if let Some(kids) = d.get("Kids").and_then(|v| doc.resolve(v).ok())
        && let Some(arr) = kids.as_array() {
            for kid in arr {
                collect_name_tree(doc, kid, out);
            }
        }
}

fn split_folder_prefix(embedded_key: &str, uf: &str) -> (i64, String) {
    if let Some(rest) = embedded_key.strip_prefix('<')
        && let Some(close) = rest.find('>')
            && let Ok(id) = rest[..close].parse::<i64>() {
                return (id, uf.to_string());
            }
    (0, uf.to_string())
}

fn pdf_to_collection_value(obj: &PdfObject) -> Option<CollectionValue> {
    match obj {
        PdfObject::Int(i) => Some(CollectionValue::Number(*i as f64)),
        PdfObject::Real(r) => Some(CollectionValue::Number(*r)),
        PdfObject::Str(b) => {
            let s = decode_pdf_text_string(b);
            if s.starts_with("D:") {
                Some(CollectionValue::Date(s))
            } else {
                Some(CollectionValue::Text(s))
            }
        }
        PdfObject::Name(n) => Some(CollectionValue::Text(n.clone())),
        _ => None,
    }
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].to_string())
}

fn default_true() -> bool {
    true
}

pub fn compute_md5_hex(data: &[u8]) -> String {
    let mut hasher = Md5::new();
    hasher.update(data);
    let digest = hasher.finalize();
    bytes_to_upper_hex(&digest)
}

pub fn bytes_to_upper_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02X}"));
    }
    s
}

pub fn split_stem_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx + 1..]),
        _ => (name, ""),
    }
}

pub fn guess_mime_type(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "csv" => "text/csv",
        "txt" | "md" => "text/plain",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

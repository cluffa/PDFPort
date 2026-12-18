pub mod cover_template;
pub mod docx_to_pdf;
pub mod error;
pub mod flate;
pub mod image_to_pdf;
pub mod pdf;
pub mod portfolio;
pub mod writer;

pub use docx_to_pdf::{
    detect_docx_limitations, docx_to_pdf, docx_to_pdf_with_warnings, is_convertible_docx,
};
pub use error::{PdfPortError, Result};
pub use image_to_pdf::{image_to_pdf, is_convertible_image};
pub use pdf::parser::{PdfDocument, RawObjectSummary, XrefEntry};
pub use portfolio::{
    AddFileOptions, AddOutcome, CollectionValue, DocumentMetadata, Portfolio, PortfolioFile,
    PortfolioFolder, PortfolioInspection, SchemaField, ThumbnailImage, ViewMode, compute_md5_hex,
    default_acrobat_schema, guess_mime_type,
};
pub use writer::serialize_portfolio;

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("fixtures")
    }

    #[test]
    fn parse_and_byte_exact_roundtrip_nested_folders_ui() {
        let ref_path = fixture_dir().join("NestedFoldersUI.pdf");
        let ref_bytes = std::fs::read(&ref_path).expect("read NestedFoldersUI.pdf fixture");

        let portfolio = Portfolio::from_bytes(&ref_bytes).expect("parse NestedFoldersUI.pdf");
        assert_eq!(portfolio.files.len(), 6);
        assert_eq!(portfolio.folders.len(), 4);
        assert_eq!(portfolio.view_mode, ViewMode::Tile);
        assert_eq!(portfolio.initial_document.as_deref(), Some("top_level.pdf"));

        let regenerated = serialize_portfolio(&portfolio).expect("serialize portfolio");
        assert_eq!(regenerated, ref_bytes);

        let ref_sha = format!("{:x}", Sha256::digest(&ref_bytes));
        let gen_sha = format!("{:x}", Sha256::digest(&regenerated));
        assert_eq!(gen_sha, ref_sha);
    }

    #[test]
    fn build_from_raw_images_jpg_png_matches_acrobat_byte_for_byte() {
        let dir = fixture_dir();
        let ref_bytes = std::fs::read(dir.join("ImagesJpgPng.pdf")).expect("read ref");
        let raw_dir = dir.join("images_jpg_png");

        let mut p = Portfolio {
            metadata: DocumentMetadata {
                creation_date: "D:20261217123731-05'00'".into(),
                mod_date: "D:20261217123749-05'00'".into(),
                creator: "Adobe Acrobat 26.3.22210".into(),
                producer: "Adobe Acrobat 26.3.22210".into(),
                document_id: "uuid:2d7598db-3b0a-4510-bc0a-4ac1c570a3fa".into(),
                instance_id: "uuid:5cf00bfb-55bd-5e46-91f3-6978ca0a23d2".into(),
                trailer_id: [
                    "53DD384A7DEA5F4182E5E19ABD2763FC".into(),
                    "FBC34DFEA7744D5FACFDE8E572FC0C2C".into(),
                ],
            },
            ..Default::default()
        };

        let dt = "D:20261217122047-05'00'";
        for (fname, ord) in [
            ("photo_color.jpg", 0.0),
            ("graphic.png", 1.0),
            ("small_icon.png", 2.0),
            ("accompanying.pdf", 3.0),
        ] {
            let bytes = std::fs::read(raw_dir.join(fname)).unwrap();
            p.add_file(
                fname,
                bytes,
                0,
                "",
                Some(dt.into()),
                Some(dt.into()),
                true,
            )
            .unwrap();
            p.update_file_metadata(fname, None, Some(ord), None).unwrap();
        }
        p.initial_document = Some("photo_color.jpg".into());

        let built = serialize_portfolio(&p).expect("serialize from scratch");
        assert_eq!(built.len(), ref_bytes.len());
        assert_eq!(built, ref_bytes);
    }

    #[test]
    fn container_editor_operations_and_nested_folders_roundtrip() {
        let mut p = Portfolio::default();
        let fid = p.create_folder(0, "Claims").unwrap();
        let sub_fid = p.create_folder(fid, "2026").unwrap();

        p.add_file("cover.txt", b"hello portfolio".to_vec(), 0, "Root note", None, None, false)
            .unwrap();
        p.add_file("claim1.pdf", b"%PDF-1.4\n%%EOF\n".to_vec(), sub_fid, "Claim #1", None, None, false)
            .unwrap();

        let bytes = serialize_portfolio(&p).expect("serialize nested portfolio");
        let reparsed = Portfolio::from_bytes(&bytes).expect("reparse nested portfolio");

        assert_eq!(reparsed.folders.len(), 3);
        assert_eq!(reparsed.files.len(), 2);
        let claim = reparsed.get_file("claim1.pdf").expect("find claim1.pdf");
        assert_eq!(claim.folder_id, sub_fid);
        assert_eq!(claim.description, "Claim #1");
        assert_eq!(claim.data, b"%PDF-1.4\n%%EOF\n");

        // Test rename & remove
        let mut edited = reparsed;
        edited.rename_file("cover.txt", "readme.txt").unwrap();
        edited.remove_file("claim1.pdf").unwrap();
        let bytes2 = serialize_portfolio(&edited).expect("re-serialize edited");
        let reparsed2 = Portfolio::from_bytes(&bytes2).expect("reparse edited");
        assert_eq!(reparsed2.files.len(), 1);
        assert_eq!(reparsed2.files[0].name, "readme.txt");
    }

    #[test]
    fn roundtrip_all_nine_source_fixture_sets() {
        let dir = fixture_dir();
        let sets = [
            "single_pdf",
            "pdfs_only",
            "images_jpg_png",
            "images_mixed",
            "mixed_docs",
            "many_files",
            "unicode_names",
            "downloaded",
            "nested_folder",
        ];

        fn ingest(p: &mut Portfolio, path: &std::path::Path, folder_id: i64) -> usize {
            let mut entries: Vec<_> = std::fs::read_dir(path)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect();
            entries.sort();
            let mut count = 0;
            for entry in entries {
                let name = entry.file_name().unwrap().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if entry.is_dir() {
                    let sub_id = p.create_folder(folder_id, &name).unwrap();
                    count += ingest(p, &entry, sub_id);
                } else {
                    let data = std::fs::read(&entry).unwrap();
                    p.add_file(&name, data, folder_id, "", None, None, true)
                        .unwrap();
                    count += 1;
                }
            }
            count
        }

        for set in sets {
            let set_dir = dir.join(set);
            if !set_dir.exists() {
                continue;
            }
            let mut p = Portfolio::default();
            let expected_count = ingest(&mut p, &set_dir, 0);
            assert!(expected_count > 0, "fixture set {set} was empty");

            let bytes1 = serialize_portfolio(&p).unwrap_or_else(|e| panic!("{set} serialize1: {e}"));
            let parsed = Portfolio::from_bytes(&bytes1).unwrap_or_else(|e| panic!("{set} parse: {e}"));
            assert_eq!(parsed.files.len(), expected_count, "{set} file count mismatch");
            assert_eq!(parsed.folders.len(), p.folders.len(), "{set} folder count mismatch");

            for orig in &p.files {
                let got = parsed
                    .get_file(&orig.embedded_key())
                    .unwrap_or_else(|| panic!("{set} missing {}", orig.embedded_key()));
                assert_eq!(got.data, orig.data, "{set} data mismatch for {}", orig.name);
                assert_eq!(got.folder_id, orig.folder_id, "{set} folder mismatch for {}", orig.name);
            }

            // Second serialization must be 100% deterministic byte-for-byte!
            let bytes2 = serialize_portfolio(&parsed).unwrap_or_else(|e| panic!("{set} serialize2: {e}"));
            assert_eq!(bytes1, bytes2, "{set} re-serialization was not byte-stable");
        }
    }

    #[test]
    fn byte_exact_roundtrip_all_acrobat_references() {
        let dir = fixture_dir();
        let mut refs: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".pdf"))
            .collect();
        refs.sort();
        assert!(refs.len() >= 12, "expected at least 12 Acrobat reference PDFs, found {}", refs.len());
        let mut failures = Vec::new();
        for name in &refs {
            let ref_bytes = std::fs::read(dir.join(name)).unwrap();
            let portfolio = Portfolio::from_bytes(&ref_bytes).unwrap();
            let gen_bytes = serialize_portfolio(&portfolio).unwrap();
            if gen_bytes == ref_bytes {
                println!("PASS 100% BYTE MATCH: {name} ({} bytes)", ref_bytes.len());
            } else {
                let first = gen_bytes
                    .iter()
                    .zip(ref_bytes.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(gen_bytes.len().min(ref_bytes.len()));
                let lo = first.saturating_sub(24);
                let hi_g = (first + 64).min(gen_bytes.len());
                let hi_r = (first + 64).min(ref_bytes.len());
                let msg = format!(
                    "DIFF {name}: gen={} ref={} first_diff={first}\n  GEN: {:?}\n  REF: {:?}",
                    gen_bytes.len(),
                    ref_bytes.len(),
                    String::from_utf8_lossy(&gen_bytes[lo..hi_g]),
                    String::from_utf8_lossy(&ref_bytes[lo..hi_r]),
                );
                println!("{msg}");
                failures.push(msg);
            }
        }
        assert!(failures.is_empty(), "{} fixture(s) differed:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn convert_images_to_pdf_by_default_across_all_formats() {
        let dir = fixture_dir().join("images_mixed");
        let mut p = Portfolio::default();
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();

        for path in &entries {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let data = std::fs::read(path).unwrap();
            let added = p
                .add_file_with_options(&name, data, AddFileOptions::default())
                .unwrap_or_else(|e| panic!("convert {name}: {e}"));
            assert!(added.ends_with(".pdf"), "expected .pdf, got {added}");
        }

        // All 6 images (BMP, GIF, JPG, TIFF, WebP, transparent PNG) converted to valid PDFs!
        assert_eq!(p.files.len(), 6);
        for f in &p.files {
            assert_eq!(f.mime_type, "application/pdf");
            assert!(f.data.starts_with(b"%PDF-1.6"), "{} not PDF 1.6", f.name);
            // Every converted PDF must itself parse cleanly as a valid PDF with 1 Page + Image XObject!
            let inner_doc = PdfDocument::parse(&f.data)
                .unwrap_or_else(|e| panic!("parse converted {}: {e}", f.name));
            let has_image = inner_doc.objects.values().any(|o| {
                o.as_dict()
                    .and_then(|d| d.get("Subtype"))
                    .and_then(|v| v.as_name())
                    == Some("Image")
            });
            assert!(has_image, "converted {} missing Image XObject", f.name);
        }

        // Verify transparent.png preserved its /SMask!
        let transparent = p.get_file("transparent.pdf").expect("transparent.pdf");
        let tdoc = PdfDocument::parse(&transparent.data).unwrap();
        let has_smask = tdoc
            .objects
            .values()
            .any(|o| o.as_dict().is_some_and(|d| d.contains_key("SMask")));
        assert!(has_smask, "transparent.pdf should preserve alpha /SMask");

        // Verify the entire converted portfolio serializes & round-trips cleanly!
        let out = serialize_portfolio(&p).unwrap();
        let reparsed = Portfolio::from_bytes(&out).unwrap();
        assert_eq!(reparsed.files.len(), 6);
    }

    #[test]
    fn adding_portfolio_extracts_its_files_by_default() {
        let dir = fixture_dir();
        let base_bytes = std::fs::read(dir.join("ImagesJpgPng.pdf")).unwrap();
        let incoming_bytes = std::fs::read(dir.join("NestedFoldersUI.pdf")).unwrap();

        // Default add_file_detailed: automatically unpacks incoming portfolio's files & folders
        // (and converts its embedded images to PDF by default!)
        let mut p = Portfolio::from_bytes(&base_bytes).unwrap();
        let outcome = p
            .add_file_detailed(
                "NestedFoldersUI.pdf",
                incoming_bytes.clone(),
                AddFileOptions::default(),
            )
            .unwrap();
        assert!(outcome.unpacked_portfolio);
        assert_eq!(outcome.added_names.len(), 6);
        assert_eq!(outcome.converted_images, 3); // inner_image.jpg + 2x file_03.png
        assert_eq!(p.files.len(), 10); // 4 original + 6 extracted
        assert_eq!(p.folders.len(), 4); // root + Subfolder A, Inner Folder, Subfolder B

        let serialized = serialize_portfolio(&p).unwrap();
        let reparsed = Portfolio::from_bytes(&serialized).unwrap();
        assert_eq!(reparsed.files.len(), 10);
        assert_eq!(reparsed.folders.len(), 4);

        // Opt-out (`unpack_portfolios: false`): embeds the portfolio PDF intact as a single attachment
        let mut p_nested = Portfolio::from_bytes(&base_bytes).unwrap();
        let nested_out = p_nested
            .add_file_detailed(
                "NestedFoldersUI.pdf",
                incoming_bytes,
                AddFileOptions {
                    unpack_portfolios: false,
                    ..AddFileOptions::default()
                },
            )
            .unwrap();
        assert!(!nested_out.unpacked_portfolio);
        assert_eq!(nested_out.added_names, vec!["NestedFoldersUI.pdf"]);
        assert_eq!(p_nested.files.len(), 5);
        assert!(Portfolio::is_portfolio_bytes(
            &p_nested.get_file("NestedFoldersUI.pdf").unwrap().data
        ));
    }

    #[test]
    fn convert_docx_to_pdf_by_default_and_preserve_when_opted_out() {
        let dir = fixture_dir();
        let docx_bytes = std::fs::read(dir.join("mixed_docs/memo.docx")).unwrap();
        assert!(is_convertible_docx("memo.docx", &docx_bytes));

        // Default add: converts memo.docx -> memo.pdf
        let mut p = Portfolio::default();
        let out = p
            .add_file_detailed("memo.docx", docx_bytes.clone(), AddFileOptions::default())
            .unwrap();
        assert_eq!(out.added_names, vec!["memo.pdf"]);
        assert_eq!(out.converted_docx, 1);
        assert_eq!(out.converted_images, 0);

        let pdf_file = p.get_file("memo.pdf").unwrap();
        assert_eq!(pdf_file.mime_type, "application/pdf");
        assert!(pdf_file.data.starts_with(b"%PDF-1.6"));
        let parsed = PdfDocument::parse(&pdf_file.data).expect("valid converted DOCX PDF");
        assert!(parsed.objects.len() >= 9);

        // Portfolio round-trip with converted DOCX PDF
        let ser = serialize_portfolio(&p).unwrap();
        let reparsed = Portfolio::from_bytes(&ser).unwrap();
        assert_eq!(reparsed.files.len(), 1);
        assert_eq!(reparsed.files[0].name, "memo.pdf");

        // Opt-out: preserves original memo.docx natively, and docx_to_pdf still works for live preview
        let mut p_native = Portfolio::default();
        let native_out = p_native
            .add_file_detailed(
                "memo.docx",
                docx_bytes,
                AddFileOptions {
                    convert_docx_to_pdf: false,
                    ..AddFileOptions::default()
                },
            )
            .unwrap();
        assert_eq!(native_out.added_names, vec!["memo.docx"]);
        assert_eq!(native_out.converted_docx, 0);
        let stored = p_native.get_file("memo.docx").unwrap();
        let (preview_name, preview_pdf) =
            docx_to_pdf(&stored.name, &stored.data, &stored.creation_date, &stored.mod_date)
                .unwrap();
        assert_eq!(preview_name, "memo.pdf");
        assert!(PdfDocument::parse(&preview_pdf).is_ok());

        // Also verify Muse's full Word document fixture (`office_suite/letter.docx`) with headings & tables
        let letter_path = dir.join("office_suite/letter.docx");
        if letter_path.exists() {
            let letter_bytes = std::fs::read(&letter_path).unwrap();
            let (lname, lpdf) =
                docx_to_pdf("letter.docx", &letter_bytes, "D:20261217120000Z", "D:20261217120000Z")
                    .unwrap();
            assert_eq!(lname, "letter.pdf");
            assert!(PdfDocument::parse(&lpdf).is_ok());
        }
    }

    #[test]
    fn docx_converter_handles_headings_lists_tables_and_page_breaks() {
        // Construct a minimal stored-entry ZIP containing a rich word/document.xml
        let doc_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Quarterly Report</w:t></w:r></w:p>
    <w:p>
      <w:r><w:t>Normal text with </w:t></w:r>
      <w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>
      <w:r><w:t>, </w:t></w:r>
      <w:r><w:rPr><w:i/><w:u w:val="single"/><w:color w:val="107C41"/></w:rPr><w:t>styled</w:t></w:r>
      <w:r><w:t> &amp; smart &#x201C;quotes&#x201D;.</w:t></w:r>
    </w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>First bullet point</w:t></w:r></w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Item</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Amount</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>License</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>$0.00</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
    <w:p><w:r><w:br w:type="page"/><w:t>Second page content</w:t></w:r></w:p>
  </w:body>
</w:document>"#;

        let name = b"word/document.xml";
        let mut zip = Vec::new();
        // Local file header (method 0 = stored)
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&(doc_xml.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(doc_xml.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(doc_xml);
        let cd_offset = zip.len() as u32;
        // Central directory header
        zip.extend_from_slice(b"PK\x01\x02");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&(doc_xml.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(doc_xml.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(name);
        let cd_size = (zip.len() as u32) - cd_offset;
        // End of central directory
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());

        let (pdf_name, pdf_bytes) =
            docx_to_pdf("Report.docx", &zip, "D:20261217120000Z", "D:20261217120000Z").unwrap();
        assert_eq!(pdf_name, "Report.pdf");
        let parsed = PdfDocument::parse(&pdf_bytes).expect("parse 2-page converted DOCX PDF");
        let pages_dict = parsed.objects.get(&2).unwrap().as_dict().unwrap();
        assert_eq!(pages_dict.get("Count").and_then(|v| v.as_int()), Some(2));
        // Simple report with headings, bullets, and standard table should have zero limitation warnings
        assert!(detect_docx_limitations(&zip).is_empty());

        // Complex DOCX with merged cells, floating drawing, text box, equation, and header triggers warnings
        let complex_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
            xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Merged</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
    <w:p><w:r><w:drawing><wp:anchor/></w:drawing></w:r></w:p>
    <w:p><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></w:p>
    <w:p><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></w:p>
  </w:body>
</w:document>"#;
        let mut czip = Vec::new();
        let entries: &[(&[u8], &[u8])] = &[
            (b"word/document.xml", complex_xml),
            (b"word/header1.xml", b"<w:hdr/>"),
        ];
        let mut cd = Vec::new();
        for &(ename, edata) in entries {
            let l_off = czip.len() as u32;
            czip.extend_from_slice(b"PK\x03\x04");
            czip.extend_from_slice(&20u16.to_le_bytes());
            czip.extend_from_slice(&0u16.to_le_bytes());
            czip.extend_from_slice(&0u16.to_le_bytes());
            czip.extend_from_slice(&0u16.to_le_bytes());
            czip.extend_from_slice(&0u16.to_le_bytes());
            czip.extend_from_slice(&0u32.to_le_bytes());
            czip.extend_from_slice(&(edata.len() as u32).to_le_bytes());
            czip.extend_from_slice(&(edata.len() as u32).to_le_bytes());
            czip.extend_from_slice(&(ename.len() as u16).to_le_bytes());
            czip.extend_from_slice(&0u16.to_le_bytes());
            czip.extend_from_slice(ename);
            czip.extend_from_slice(edata);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(edata.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(edata.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(ename.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&l_off.to_le_bytes());
            cd.extend_from_slice(ename);
        }
        let cd_off = czip.len() as u32;
        czip.extend_from_slice(&cd);
        czip.extend_from_slice(b"PK\x05\x06");
        czip.extend_from_slice(&0u16.to_le_bytes());
        czip.extend_from_slice(&0u16.to_le_bytes());
        czip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        czip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        czip.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        czip.extend_from_slice(&cd_off.to_le_bytes());
        czip.extend_from_slice(&0u16.to_le_bytes());

        let (_, _, warns) =
            docx_to_pdf_with_warnings("Complex.docx", &czip, "D:20261217120000Z", "D:20261217120000Z")
                .unwrap();
        assert!(warns.iter().any(|w| w == "merged table cells"));
        assert!(warns.iter().any(|w| w == "floating/wrapped images"));
        assert!(warns.iter().any(|w| w == "text boxes or shapes"));
        assert!(warns.iter().any(|w| w == "math equations"));
        assert!(warns.iter().any(|w| w == "headers/footers"));
    }
}

use crate::cover_template::{CoverTemplate, render_template};
use crate::error::Result;
use crate::flate::{AcrobatFlateProfile, compress_acrobat, encode_png_up};
use crate::pdf::object::{
    encode_pdf_legacy_f_macroman, encode_pdf_literal_bytes, encode_pdf_name, encode_pdf_uf_string,
    encode_pdf_utf16be_literal,
};
use crate::portfolio::{CollectionValue, Portfolio, PortfolioFile, PortfolioFolder, SchemaField};
use std::collections::BTreeMap;

/// Serialize a `Portfolio` into a linearized Adobe Acrobat Pro-compatible PDF Portfolio.
pub fn serialize_portfolio(portfolio: &Portfolio) -> Result<Vec<u8>> {
    let tmpl = CoverTemplate::load();

    // Sort files by UTF-16BE EmbeddedFiles name-tree key (Acrobat requirement).
    let mut files: Vec<&PortfolioFile> = portfolio.files.iter().collect();
    files.sort_by(|a, b| {
        let ka: Vec<u16> = a.embedded_key().encode_utf16().collect();
        let kb: Vec<u16> = b.embedded_key().encode_utf16().collect();
        ka.cmp(&kb)
    });
    let f_count = files.len() as u32;

    // Files with `/Thumb` streams (allocated in reverse right after embedded file streams)
    let thumb_file_indices: Vec<usize> = files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.thumbnail.as_ref().map(|_| i))
        .collect();
    let thumb_count = thumb_file_indices.len() as u32;

    // Files with `/CI` dicts (allocated in reverse inside `core_objstm`)
    let ci_file_indices: Vec<usize> = files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| if f.has_ci { Some(i) } else { None })
        .collect();
    let ci_count = ci_file_indices.len() as u32;

    // --- Section 2 object numbers (1 .. part1_base - 1) ---
    // 1: ObjStm for StructTreeRoot (19 objects: struct_base .. struct_base + 18)
    // 2 .. 1 + f_count: Embedded file streams
    // thumb_base .. thumb_base + thumb_count - 1: Thumbnail image streams (reverse order)
    // meta_obj = 2 + f_count + thumb_count
    // core_objstm = meta_obj + 1 (Pages, EmbeddedFiles, Filespecs, CIs)
    // info_objstm = meta_obj + 2 (Info)
    // main_xref_obj = meta_obj + 3
    // struct_base = main_xref_obj + 1 (19 objects)
    // pages_obj = struct_base + 19
    // ef_tree_obj = struct_base + 20
    // fs_base = struct_base + 21 (f_count objects)
    // ci_base = fs_base + f_count (ci_count objects)
    // info_obj = ci_base + ci_count
    // part1_base = info_obj + 1
    let has_ef_tree = f_count > 0;
    let thumb_base = 2 + f_count;
    let meta_obj = thumb_base + thumb_count;
    let core_objstm = meta_obj + 1;
    let info_objstm = meta_obj + 2;
    let main_xref_obj = meta_obj + 3;
    let struct_base = main_xref_obj + 1;
    let pages_obj = struct_base + 19;
    let ef_tree_obj = struct_base + 20;
    let fs_base = struct_base + 20 + u32::from(has_ef_tree);
    let ci_base = fs_base + f_count;
    let info_obj = ci_base + ci_count;
    let part1_base = info_obj + 1;

    // Map file index -> thumb obj num (reverse allocated to match Acrobat!)
    let mut file_thumb_obj: BTreeMap<usize, u32> = BTreeMap::new();
    for (rev_pos, &file_idx) in thumb_file_indices.iter().rev().enumerate() {
        file_thumb_obj.insert(file_idx, thumb_base + rev_pos as u32);
    }

    // Map file index -> CI obj num (reverse allocated to match Acrobat!)
    let mut file_ci_obj: BTreeMap<usize, u32> = BTreeMap::new();
    for (rev_pos, &file_idx) in ci_file_indices.iter().rev().enumerate() {
        file_ci_obj.insert(file_idx, ci_base + rev_pos as u32);
    }

    // --- Section 1 object numbers (part1_base .. hint_obj) ---
    let lin_obj = part1_base;
    let catalog_obj = part1_base + 1;
    let page_obj = part1_base + 2;
    let first_objstm = part1_base + 3;
    // cover_streams: part1_base + 4 ..= part1_base + 30 (27 streams)
    let first_xref_obj = part1_base + 31;

    // Objects inside `first_objstm`:
    let names_obj = part1_base + 32;
    let js_names_obj = part1_base + 33;
    let js_action_obj = part1_base + 34;
    let coll_obj = part1_base + 35;
    let root_folder_obj = part1_base + 36;
    let reorder_obj = part1_base + 37;
    let schema_obj = part1_base + 38;

    let mut sorted_schema: Vec<&SchemaField> = portfolio.schema.iter().collect();
    sorted_schema.sort_by(|a, b| a.key.cmp(&b.key));
    let schema_field_base = schema_obj + 1;

    // Order folders: root (ID=0) at `root_folder_obj`, non-root folders in DFS pre-order
    // immediately after schema fields (each followed by its optional `/CI` object).
    let root_folder = portfolio
        .folders
        .iter()
        .find(|f| f.id == 0)
        .expect("portfolio must contain root folder 0");

    let mut dfs_nonroot: Vec<&PortfolioFolder> = Vec::new();
    collect_folders_dfs(&portfolio.folders, 0, &mut dfs_nonroot);

    let mut folder_obj_map: BTreeMap<i64, u32> = BTreeMap::new();
    let mut folder_ci_map: BTreeMap<i64, u32> = BTreeMap::new();
    folder_obj_map.insert(0, root_folder_obj);

    let mut next_obj = schema_field_base + sorted_schema.len() as u32;
    for f in &dfs_nonroot {
        folder_obj_map.insert(f.id, next_obj);
        next_obj += 1;
        if f.order.is_some() {
            folder_ci_map.insert(f.id, next_obj);
            next_obj += 1;
        }
    }

    let cover_res_base = next_obj;
    let cover_res_count = tmpl.cover_resources.len() as u32; // 58
    let hint_obj = cover_res_base + cover_res_count;
    let total_objects = hint_obj + 1;

    // --- Pre-build deterministic content of Section 1 objects ---
    let ext_part = match portfolio.adbe_extension_level {
        Some(lvl) => format!("/Extensions<</ADBE<</BaseVersion/1.7/ExtensionLevel {lvl}>>>>"),
        None => String::new(),
    };
    let catalog_body = format!(
        "<</Collection {coll_obj} 0 R{ext_part}/Lang(en)/MarkInfo<</Marked true>>/Metadata {meta_obj} 0 R/Names {names_obj} 0 R/PageMode/UseAttachments/Pages {pages_obj} 0 R/StructTreeRoot {struct_base} 0 R/Type/Catalog/ViewerPreferences<</Direction/L2R>>>>"
    );
    let catalog_bytes = wrap_direct_obj(catalog_obj, catalog_body.as_bytes());

    let page_dict =
        render_template(&tmpl.page_dict, part1_base, struct_base, pages_obj, cover_res_base);
    let page_bytes = wrap_direct_obj(page_obj, &page_dict);

    // Build `first_objstm`
    let mut first_stm_items: Vec<(u32, Vec<u8>)> = Vec::new();
    let names_body = if has_ef_tree {
        format!("<</EmbeddedFiles {ef_tree_obj} 0 R/JavaScript {js_names_obj} 0 R>>")
    } else {
        format!("<</JavaScript {js_names_obj} 0 R>>")
    };
    first_stm_items.push((names_obj, names_body.into_bytes()));
    first_stm_items.push((
        js_names_obj,
        format!("<</Names[(ADBE::FileAttachmentsCompatibility\0){js_action_obj} 0 R]>>")
            .into_bytes(),
    ));
    first_stm_items.push((js_action_obj, tmpl.compat_js_bytes()));

    let coll_dict =
        build_collection_dict(portfolio, &files, root_folder_obj, reorder_obj, schema_obj);
    first_stm_items.push((coll_obj, coll_dict));

    // Root folder (`root_folder_obj`)
    let root_folder_dict = build_folder_dict(
        root_folder,
        &portfolio.folders,
        &folder_obj_map,
        &folder_ci_map,
    );
    first_stm_items.push((root_folder_obj, root_folder_dict));

    // Reorder field name (`reorder_obj`)
    let reorder_name = portfolio
        .reorder_field
        .as_deref()
        .unwrap_or("adobe:Order");
    first_stm_items.push((reorder_obj, encode_pdf_name(reorder_name).into_bytes()));

    // Schema dict (`schema_obj`) + SchemaField dicts
    let mut schema_dict = Vec::from(b"<<".as_slice());
    for (idx, field) in sorted_schema.iter().enumerate() {
        let fobj = schema_field_base + idx as u32;
        schema_dict.extend_from_slice(encode_pdf_name(&field.key).as_bytes());
        schema_dict.extend_from_slice(format!(" {fobj} 0 R").as_bytes());
    }
    schema_dict.extend_from_slice(b">>");
    first_stm_items.push((schema_obj, schema_dict));

    for (idx, field) in sorted_schema.iter().enumerate() {
        let fobj = schema_field_base + idx as u32;
        first_stm_items.push((fobj, build_schema_field_dict(field)));
    }

    // Non-root folders (and their optional `/CI` dicts) in DFS pre-order
    for folder in &dfs_nonroot {
        let fobj = folder_obj_map[&folder.id];
        let fdict = build_folder_dict(
            folder,
            &portfolio.folders,
            &folder_obj_map,
            &folder_ci_map,
        );
        first_stm_items.push((fobj, fdict));
        if let Some(ord) = folder.order {
            let ci_obj = folder_ci_map[&folder.id];
            first_stm_items.push((
                ci_obj,
                format!("<</adobe:Order {}>>", format_pdf_real(ord)).into_bytes(),
            ));
        }
    }

    // 58 cover resources
    for (idx, res_tmpl) in tmpl.cover_resources.iter().enumerate() {
        let obj_num = cover_res_base + idx as u32;
        let rendered =
            render_template(res_tmpl, part1_base, struct_base, pages_obj, cover_res_base);
        first_stm_items.push((obj_num, rendered));
    }

    let first_objstm_bytes = build_objstm(
        first_objstm,
        &first_stm_items,
        AcrobatFlateProfile::StructureBlock,
    )?;

    // Build 27 cover streams (`part1_base + 4 ..= part1_base + 30`)
    let mut cover_stream_objs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(tmpl.cover_streams.len());
    for cs in &tmpl.cover_streams {
        let obj_num = part1_base + cs.offset;
        let dict_bytes =
            render_template(&cs.dict, part1_base, struct_base, pages_obj, cover_res_base);
        let raw_data = CoverTemplate::stream_bytes(cs);
        cover_stream_objs.push((obj_num, wrap_stream_obj(obj_num, &dict_bytes, &raw_data)));
    }

    // --- Pre-build deterministic content of Section 2 objects ---
    // Obj 1: StructTreeRoot ObjStm (19 objects: struct_base .. struct_base + 18)
    let struct_items: Vec<(u32, Vec<u8>)> = tmpl
        .struct_tree
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            (
                struct_base + idx as u32,
                render_template(s, part1_base, struct_base, pages_obj, cover_res_base),
            )
        })
        .collect();
    let struct_objstm_bytes = build_objstm(1, &struct_items, AcrobatFlateProfile::StructurePartial)?;

    // Obj 2 .. 1+F: Embedded file streams
    let mut ef_stream_objs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(files.len());
    for (idx, file) in files.iter().enumerate() {
        let obj_num = 2 + idx as u32;
        let compressed = compress_acrobat(&file.data, AcrobatFlateProfile::EmbeddedFile)?;
        let md5 = if file.md5_checksum.len() == 32 {
            file.md5_checksum.to_ascii_uppercase()
        } else {
            crate::portfolio::compute_md5_hex(&file.data)
        };
        let escaped_mime = encode_pdf_name(&file.mime_type);
        let dict = format!(
            "<</DL {}/Filter/FlateDecode/Length {}/Params<</CheckSum<{}>/CreationDate({})/ModDate({})/Size {}>>/Subtype{}>>",
            file.data.len(),
            compressed.len(),
            md5,
            file.creation_date,
            file.mod_date,
            file.data.len(),
            escaped_mime,
        );
        ef_stream_objs.push((obj_num, wrap_stream_obj(obj_num, dict.as_bytes(), &compressed)));
    }

    // Optional `/Thumb` streams (`thumb_base .. thumb_base + thumb_count - 1`, reverse file order)
    let mut thumb_stream_objs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(thumb_file_indices.len());
    for (rev_pos, &file_idx) in thumb_file_indices.iter().rev().enumerate() {
        let obj_num = thumb_base + rev_pos as u32;
        let thumb = files[file_idx].thumbnail.as_ref().unwrap();
        let compressed = compress_acrobat(&thumb.data, AcrobatFlateProfile::EmbeddedFile)?;
        let dict = format!(
            "<</BitsPerComponent {}/ColorSpace{}/Filter/FlateDecode/Height {}/Length {}/Subtype/Image/Width {}>>",
            thumb.bits_per_component,
            encode_pdf_name(&thumb.color_space),
            thumb.height,
            compressed.len(),
            thumb.width,
        );
        thumb_stream_objs.push((obj_num, wrap_stream_obj(obj_num, dict.as_bytes(), &compressed)));
    }

    // Obj `meta_obj`: XMP Metadata stream
    let xmp_data = build_xmp_metadata(portfolio);
    let xmp_dict = format!("<</Length {}/Subtype/XML/Type/Metadata>>", xmp_data.len());
    let meta_bytes = wrap_stream_obj(meta_obj, xmp_dict.as_bytes(), &xmp_data);

    // Obj `core_objstm`: Pages, EmbeddedFiles, Filespecs, CIs
    let mut core_items: Vec<(u32, Vec<u8>)> = Vec::new();
    core_items.push((
        pages_obj,
        format!("<</Count 1/Kids[{page_obj} 0 R]/Type/Pages>>").into_bytes(),
    ));

    // EmbeddedFiles name tree (`ef_tree_obj`, omitted by Acrobat when portfolio has 0 files)
    if has_ef_tree {
        let mut ef_names_dict = Vec::from(b"<</Names[".as_slice());
        for (idx, file) in files.iter().enumerate() {
            let fs_num = fs_base + idx as u32;
            ef_names_dict.extend_from_slice(&encode_pdf_utf16be_literal(&file.embedded_key()));
            ef_names_dict.extend_from_slice(format!("{fs_num} 0 R").as_bytes());
        }
        ef_names_dict.extend_from_slice(b"]>>");
        core_items.push((ef_tree_obj, ef_names_dict));
    }

    // Filespecs (`fs_base .. fs_base + F - 1`)
    for (idx, file) in files.iter().enumerate() {
        let fs_num = fs_base + idx as u32;
        let stream_num = 2 + idx as u32;
        let mut fs = Vec::from(b"<<".as_slice());
        if let Some(&ci_num) = file_ci_obj.get(&idx) {
            fs.extend_from_slice(format!("/CI {ci_num} 0 R").as_bytes());
        }
        fs.extend_from_slice(b"/Desc");
        fs.extend_from_slice(&encode_pdf_text_or_ascii(&file.description));
        fs.extend_from_slice(format!("/EF<</F {stream_num} 0 R>>/F").as_bytes());
        fs.extend_from_slice(&encode_pdf_legacy_f_macroman(&file.name));
        if let Some(&thumb_num) = file_thumb_obj.get(&idx) {
            fs.extend_from_slice(format!("/Thumb {thumb_num} 0 R").as_bytes());
        }
        fs.extend_from_slice(b"/Type/Filespec/UF");
        fs.extend_from_slice(&encode_pdf_uf_string(&file.name));
        fs.extend_from_slice(b">>");
        core_items.push((fs_num, fs));
    }

    // Collection Items (`ci_base .. ci_base + ci_count - 1`), reverse-indexed to match Acrobat!
    for (rev_pos, &file_idx) in ci_file_indices.iter().rev().enumerate() {
        let ci_num = ci_base + rev_pos as u32;
        core_items.push((ci_num, build_ci_dict(files[file_idx])));
    }

    let core_objstm_bytes = build_objstm(
        core_objstm,
        &core_items,
        AcrobatFlateProfile::StructurePartial,
    )?;

    // Obj `info_objstm`: Document Info
    let info_dict = build_info_dict(portfolio);
    let info_objstm_bytes = build_objstm(
        info_objstm,
        &[(info_obj, info_dict)],
        AcrobatFlateProfile::StructurePartial,
    )?;

    // --- Assemble fixed-point layout ---
    let header: &[u8] = b"%PDF-1.7\r%\xe2\xe3\xcf\xd3\r\n"; // 16 bytes
    let first_xref_offset: usize = 116;
    let part1_count = total_objects - part1_base;
    let mut hint_offset: usize = 372 + 3 * (part1_count as usize); // 690 for 106 objs, 705 for 111 objs!
    let mut hint_span: usize = 235;

    let mut final_output = Vec::new();
    for _iter in 0..8 {
        let mut cur = hint_offset + hint_span;

        let catalog_off = cur;
        cur += catalog_bytes.len() + 1;
        let page_off = cur;
        cur += page_bytes.len() + 1;
        let first_objstm_off = cur;
        cur += first_objstm_bytes.len() + 1;

        let mut cover_offs = Vec::with_capacity(cover_stream_objs.len());
        for (obj_num, bytes) in &cover_stream_objs {
            cover_offs.push((*obj_num, cur, bytes.len() + 1));
            cur += bytes.len() + 1;
        }
        let end_of_first_page = cur;

        let obj1_off = cur;
        let obj1_span = struct_objstm_bytes.len() + 1;
        cur += obj1_span;

        let mut ef_offs = Vec::with_capacity(ef_stream_objs.len());
        for (obj_num, bytes) in &ef_stream_objs {
            let span = bytes.len() + 1;
            ef_offs.push((*obj_num, cur, span));
            cur += span;
        }

        let mut thumb_offs = Vec::with_capacity(thumb_stream_objs.len());
        for (obj_num, bytes) in &thumb_stream_objs {
            let span = bytes.len() + 1;
            thumb_offs.push((*obj_num, cur, span));
            cur += span;
        }

        let meta_off = cur;
        cur += meta_bytes.len() + 1;

        let core_objstm_off = cur;
        cur += core_objstm_bytes.len() + 1;

        let info_objstm_off = cur;
        let info_objstm_span = info_objstm_bytes.len() + 1;
        cur += info_objstm_span;

        let main_xref_off = cur;

        // Build Part 2 XRef (`main_xref_obj`, Index `[0 part1_base]`)
        let w1_part2 = min_bytes_for(main_xref_off as u64).max(2);
        let mut part2_entries: Vec<(u8, u64, u64)> = Vec::with_capacity(part1_base as usize);
        part2_entries.push((0, 0, 0)); // obj 0
        part2_entries.push((1, obj1_off as u64, 0)); // obj 1
        for &(_, off, _) in &ef_offs {
            part2_entries.push((1, off as u64, 0));
        }
        for &(_, off, _) in &thumb_offs {
            part2_entries.push((1, off as u64, 0));
        }
        part2_entries.push((1, meta_off as u64, 0));
        part2_entries.push((1, core_objstm_off as u64, 0));
        part2_entries.push((1, info_objstm_off as u64, 0));
        part2_entries.push((1, main_xref_off as u64, 0));
        for i in 0..struct_items.len() {
            part2_entries.push((2, 1, i as u64));
        }
        for i in 0..core_items.len() {
            part2_entries.push((2, core_objstm as u64, i as u64));
        }
        part2_entries.push((2, info_objstm as u64, 0));
        assert_eq!(part2_entries.len(), part1_base as usize);

        let main_xref_bytes = build_xref_stream(
            main_xref_obj,
            &part2_entries,
            None,
            part1_base,
            None,
            w1_part2,
            info_obj,
            catalog_obj,
            &portfolio.metadata.trailer_id,
        )?;

        let tail = format!("\rstartxref\r{first_xref_offset}\r%%EOF\r");
        let total_len = main_xref_off + main_xref_bytes.len() + tail.len();

        // Build Part 1 XRef (`first_xref_obj`, Index `[part1_base part1_count]`)
        let max_part1_off = cover_offs
            .last()
            .map(|c| c.1)
            .unwrap_or(first_objstm_off)
            .max(hint_offset);
        let w1_part1 = min_bytes_for(max_part1_off as u64).max(2);

        let mut part1_entries: Vec<(u8, u64, u64)> = Vec::with_capacity(part1_count as usize);
        part1_entries.push((1, header.len() as u64, 0));
        part1_entries.push((1, catalog_off as u64, 0));
        part1_entries.push((1, page_off as u64, 0));
        part1_entries.push((1, first_objstm_off as u64, 0));
        for &(_, off, _) in &cover_offs {
            part1_entries.push((1, off as u64, 0));
        }
        part1_entries.push((1, first_xref_offset as u64, 0));
        for i in 0..first_stm_items.len() {
            part1_entries.push((2, first_objstm as u64, i as u64));
        }
        part1_entries.push((1, hint_offset as u64, 0));
        assert_eq!(part1_entries.len(), part1_count as usize);

        let first_xref_bytes = build_xref_stream(
            first_xref_obj,
            &part1_entries,
            Some((part1_base, part1_count)),
            total_objects,
            Some(main_xref_off),
            w1_part1,
            info_obj,
            catalog_obj,
            &portfolio.metadata.trailer_id,
        )?;

        let first_eof = b"\rstartxref\r0\r%%EOF\r";
        let min_hint_offset = first_xref_offset + first_xref_bytes.len() + first_eof.len() + 2;
        let desired_hint_offset = (372 + 3 * (part1_count as usize)).max(min_hint_offset);

        // Build Hint Stream (`hint_obj`)
        let mut shared_spans = Vec::with_capacity(2 + cover_offs.len());
        shared_spans.push(page_bytes.len() + 1);
        shared_spans.push(first_objstm_bytes.len() + 1);
        for &(_, _, span) in &cover_offs {
            shared_spans.push(span);
        }

        let hint_bytes = build_hint_stream(
            hint_obj,
            page_off,
            end_of_first_page,
            hint_span,
            &shared_spans,
            (1, obj1_off, obj1_span),
            &ef_offs,
            (info_objstm, info_objstm_off, info_objstm_span),
        )?;
        let new_hint_span = hint_bytes.len() + 1;

        if desired_hint_offset != hint_offset || new_hint_span != hint_span {
            hint_offset = desired_hint_offset;
            hint_span = new_hint_span;
            continue;
        }

        // Converged! Assemble final byte buffer.
        let lin_dict = format!(
            "<</Linearized 1/L {total_len}/O {page_obj}/E {end_of_first_page}/N 1/T {}/H [ {hint_offset} {hint_span}]>>",
            main_xref_off - 1
        );
        let lin_bytes = wrap_direct_obj(lin_obj, lin_dict.as_bytes());

        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(header);
        out.extend_from_slice(&lin_bytes);
        out.push(b'\r');
        while out.len() + 1 < first_xref_offset {
            out.push(b' ');
        }
        out.push(b'\r');
        debug_assert_eq!(out.len(), first_xref_offset);

        out.extend_from_slice(&first_xref_bytes);
        out.extend_from_slice(first_eof);
        while out.len() + 1 < hint_offset {
            out.push(b' ');
        }
        out.push(b'\r');
        debug_assert_eq!(out.len(), hint_offset);

        out.extend_from_slice(&hint_bytes);
        out.push(b'\r');
        debug_assert_eq!(out.len(), catalog_off);

        out.extend_from_slice(&catalog_bytes);
        out.push(b'\r');
        out.extend_from_slice(&page_bytes);
        out.push(b'\r');
        out.extend_from_slice(&first_objstm_bytes);
        out.push(b'\r');
        for (_, bytes) in &cover_stream_objs {
            out.extend_from_slice(bytes);
            out.push(b'\r');
        }
        debug_assert_eq!(out.len(), end_of_first_page);

        out.extend_from_slice(&struct_objstm_bytes);
        out.push(b'\r');
        for (_, bytes) in &ef_stream_objs {
            out.extend_from_slice(bytes);
            out.push(b'\r');
        }
        for (_, bytes) in &thumb_stream_objs {
            out.extend_from_slice(bytes);
            out.push(b'\r');
        }
        out.extend_from_slice(&meta_bytes);
        out.push(b'\r');
        out.extend_from_slice(&core_objstm_bytes);
        out.push(b'\r');
        out.extend_from_slice(&info_objstm_bytes);
        out.push(b'\r');
        debug_assert_eq!(out.len(), main_xref_off);

        out.extend_from_slice(&main_xref_bytes);
        out.extend_from_slice(tail.as_bytes());
        debug_assert_eq!(out.len(), total_len);

        final_output = out;
        break;
    }

    Ok(final_output)
}

fn collect_folders_dfs<'a>(
    all: &'a [PortfolioFolder],
    parent_id: i64,
    out: &mut Vec<&'a PortfolioFolder>,
) {
    for f in all {
        if f.parent_id == Some(parent_id) {
            out.push(f);
            collect_folders_dfs(all, f.id, out);
        }
    }
}

fn wrap_direct_obj(obj_num: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 24);
    out.extend_from_slice(format!("{obj_num} 0 obj\r").as_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(b"\rendobj");
    out
}

fn wrap_stream_obj(obj_num: u32, dict: &[u8], stream_data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(dict.len() + stream_data.len() + 48);
    out.extend_from_slice(format!("{obj_num} 0 obj\r").as_bytes());
    out.extend_from_slice(dict);
    out.extend_from_slice(b"stream\r\n");
    out.extend_from_slice(stream_data);
    out.extend_from_slice(b"\rendstream\rendobj");
    out
}

fn build_objstm(
    obj_num: u32,
    items: &[(u32, Vec<u8>)],
    profile: AcrobatFlateProfile,
) -> Result<Vec<u8>> {
    let mut header = String::new();
    let mut body = Vec::new();
    for (num, data) in items {
        header.push_str(&format!("{num} {} ", body.len()));
        body.extend_from_slice(data);
    }
    let first = header.len();
    let mut plain = Vec::with_capacity(first + body.len());
    plain.extend_from_slice(header.as_bytes());
    plain.extend_from_slice(&body);

    let compressed = compress_acrobat(&plain, profile)?;
    let dict = format!(
        "<</Filter/FlateDecode/First {first}/Length {}/N {}/Type/ObjStm>>",
        compressed.len(),
        items.len()
    );
    Ok(wrap_stream_obj(obj_num, dict.as_bytes(), &compressed))
}

#[allow(clippy::too_many_arguments)]
fn build_xref_stream(
    obj_num: u32,
    entries: &[(u8, u64, u64)],
    index: Option<(u32, u32)>,
    size: u32,
    prev: Option<usize>,
    w1: usize,
    info_obj: u32,
    root_obj: u32,
    trailer_id: &[String; 2],
) -> Result<Vec<u8>> {
    let cols = 1 + w1 + 1;
    let mut raw_rows = Vec::with_capacity(entries.len() * cols);
    for &(f0, f1, f2) in entries {
        raw_rows.push(f0);
        for shift in (0..w1).rev() {
            raw_rows.push(((f1 >> (shift * 8)) & 0xFF) as u8);
        }
        raw_rows.push((f2 & 0xFF) as u8);
    }
    let predicted = encode_png_up(&raw_rows, cols)?;
    let compressed = compress_acrobat(&predicted, AcrobatFlateProfile::StructurePartial)?;

    let mut dict = format!(
        "<</DecodeParms<</Columns {cols}/Predictor 12>>/Filter/FlateDecode/ID[<{}><{}>]",
        trailer_id[0], trailer_id[1]
    );
    if let Some((start, count)) = index {
        dict.push_str(&format!("/Index[{start} {count}]"));
    }
    dict.push_str(&format!(
        "/Info {info_obj} 0 R/Length {}",
        compressed.len()
    ));
    if let Some(p) = prev {
        dict.push_str(&format!("/Prev {p}"));
    }
    dict.push_str(&format!(
        "/Root {root_obj} 0 R/Size {size}/Type/XRef/W[1 {w1} 1]>>"
    ));

    Ok(wrap_stream_obj(obj_num, dict.as_bytes(), &compressed))
}

#[allow(clippy::too_many_arguments)]
fn build_hint_stream(
    hint_obj: u32,
    page_off: usize,
    end_of_first_page: usize,
    hint_span: usize,
    shared_spans: &[usize],
    struct_section: (u32, usize, usize),
    ef_offs: &[(u32, usize, usize)],
    info_section: (u32, usize, usize),
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();

    // 1. Page Offset Hint Table (38 bytes)
    let num_page_objs = shared_spans.len() as u32;
    let adj_page_off = (page_off - hint_span) as u32;
    let page_len = (end_of_first_page - page_off) as u32;
    buf.extend_from_slice(&num_page_objs.to_be_bytes());
    buf.extend_from_slice(&adj_page_off.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&page_len.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&1u16.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&4u16.to_be_bytes());
    buf.extend_from_slice(&8u16.to_be_bytes());
    buf.extend_from_slice(&[0x80, 0x00]);

    // 2. Shared Object Hint Table (/S)
    let off_s = buf.len();
    let min_span = *shared_spans.iter().min().unwrap_or(&0);
    let max_delta = shared_spans
        .iter()
        .map(|&s| s - min_span)
        .max()
        .unwrap_or(0);
    let bits_delta = bit_width(max_delta as u64) as u16;
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&num_page_objs.to_be_bytes());
    buf.extend_from_slice(&num_page_objs.to_be_bytes());
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.extend_from_slice(&(min_span as u32).to_be_bytes());
    buf.extend_from_slice(&bits_delta.to_be_bytes());

    let mut bw_lens = BitWriter::new();
    for &s in shared_spans {
        bw_lens.write_bits((s - min_span) as u64, bits_delta as usize);
    }
    buf.extend_from_slice(&bw_lens.finish());

    let mut bw_flags = BitWriter::new();
    for _ in shared_spans {
        bw_flags.write_bits(0, 1);
    }
    buf.extend_from_slice(&bw_flags.finish());

    // 3. Logical Structure Hint Table (/C)
    let off_c = buf.len();
    buf.extend_from_slice(&struct_section.0.to_be_bytes());
    buf.extend_from_slice(&((struct_section.1 - hint_span) as u32).to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes());
    buf.extend_from_slice(&(struct_section.2 as u32).to_be_bytes());
    buf.extend_from_slice(&[0u8; 6]);

    // 4. Embedded File Stream Hint Table (/B)
    let off_b = if !ef_offs.is_empty() {
        let pos = buf.len();
        let first_ef_obj = ef_offs[0].0;
        let first_ef_off = (ef_offs[0].1 - hint_span) as u32;
        let count = ef_offs.len() as u32;
        let max_obj = ef_offs.iter().map(|e| e.0).max().unwrap_or(0) as u64;
        let max_len = ef_offs.iter().map(|e| e.2).max().unwrap_or(0) as u64;
        let bits_id = bit_width(max_obj).max(1) as u16;
        let bits_num = 1u16;
        let bits_len = bit_width(max_len).max(1) as u16;

        buf.extend_from_slice(&first_ef_obj.to_be_bytes());
        buf.extend_from_slice(&first_ef_off.to_be_bytes());
        buf.extend_from_slice(&count.to_be_bytes());
        buf.extend_from_slice(&bits_id.to_be_bytes());
        buf.extend_from_slice(&bits_num.to_be_bytes());
        buf.extend_from_slice(&bits_len.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());

        let mut c1 = BitWriter::new();
        for &(num, _, _) in ef_offs {
            c1.write_bits(num as u64, bits_id as usize);
        }
        buf.extend_from_slice(&c1.finish());

        let mut c2 = BitWriter::new();
        for _ in ef_offs {
            c2.write_bits(1, bits_num as usize);
        }
        buf.extend_from_slice(&c2.finish());

        let mut c3 = BitWriter::new();
        for &(_, _, span) in ef_offs {
            c3.write_bits(span as u64, bits_len as usize);
        }
        buf.extend_from_slice(&c3.finish());
        Some(pos)
    } else {
        None
    };

    // 5. Information Dictionary Hint Table (/I)
    let off_i = buf.len();
    buf.extend_from_slice(&info_section.0.to_be_bytes());
    buf.extend_from_slice(&((info_section.1 - hint_span) as u32).to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes());
    buf.extend_from_slice(&(info_section.2 as u32).to_be_bytes());

    let compressed = compress_acrobat(&buf, AcrobatFlateProfile::StructurePartial)?;
    let dict = if let Some(b_pos) = off_b {
        format!(
            "<</B {b_pos}/C {off_c}/Filter/FlateDecode/I {off_i}/Length {}/S {off_s}>>",
            compressed.len()
        )
    } else {
        format!(
            "<</C {off_c}/Filter/FlateDecode/I {off_i}/Length {}/S {off_s}>>",
            compressed.len()
        )
    };
    Ok(wrap_stream_obj(hint_obj, dict.as_bytes(), &compressed))
}

fn build_collection_dict(
    portfolio: &Portfolio,
    files: &[&PortfolioFile],
    root_folder_obj: u32,
    reorder_obj: u32,
    schema_obj: u32,
) -> Vec<u8> {
    let mut out = Vec::from(b"<<".as_slice());

    let init_doc = portfolio
        .initial_document
        .clone()
        .or_else(|| files.first().map(|f| f.embedded_key()));
    if let Some(d) = init_doc {
        out.extend_from_slice(b"/D");
        out.extend_from_slice(&encode_pdf_utf16be_literal(&d));
    }

    out.extend_from_slice(
        format!("/Folders {root_folder_obj} 0 R/Reorder {reorder_obj} 0 R/Schema {schema_obj} 0 R")
            .as_bytes(),
    );

    out.extend_from_slice(b"/Sort<<");
    if let Some(ref asc) = portfolio.sort_ascending {
        if asc.len() == 1 {
            out.extend_from_slice(format!("/A {}", asc[0]).as_bytes());
        } else if !asc.is_empty() {
            out.extend_from_slice(b"/A[");
            for (i, &b) in asc.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                out.extend_from_slice(if b { b"true" } else { b"false" });
            }
            out.push(b']');
        }
    }
    if !portfolio.sort_keys.is_empty() {
        out.extend_from_slice(b"/S[");
        for k in &portfolio.sort_keys {
            out.extend_from_slice(encode_pdf_name(k).as_bytes());
        }
        out.push(b']');
    }
    out.extend_from_slice(b">>");

    out.extend_from_slice(format!("/View/{}>>", portfolio.view_mode.to_pdf_name()).as_bytes());
    out
}

fn build_folder_dict(
    folder: &PortfolioFolder,
    all_folders: &[PortfolioFolder],
    obj_map: &BTreeMap<i64, u32>,
    ci_map: &BTreeMap<i64, u32>,
) -> Vec<u8> {
    let mut out = Vec::from(b"<<".as_slice());

    let first_child = all_folders
        .iter()
        .find(|f| f.parent_id == Some(folder.id))
        .map(|f| obj_map[&f.id]);

    let next_sibling = if let Some(pid) = folder.parent_id {
        let siblings: Vec<i64> = all_folders
            .iter()
            .filter(|f| f.parent_id == Some(pid))
            .map(|f| f.id)
            .collect();
        siblings
            .iter()
            .position(|&id| id == folder.id)
            .and_then(|pos| siblings.get(pos + 1))
            .map(|next_id| obj_map[next_id])
    } else {
        None
    };

    // Exact alphabetical dictionary keys matching Acrobat Pro!
    if let Some(&ci_obj) = ci_map.get(&folder.id) {
        out.extend_from_slice(format!("/CI {ci_obj} 0 R").as_bytes());
    }
    if let Some(c) = first_child {
        out.extend_from_slice(format!("/Child {c} 0 R").as_bytes());
    }
    if let Some(ref cd) = folder.creation_date {
        out.extend_from_slice(b"/CreationDate");
        out.extend_from_slice(&encode_pdf_literal_bytes(cd.as_bytes()));
    }
    if let Some(ref desc) = folder.description {
        out.extend_from_slice(b"/Desc");
        out.extend_from_slice(&encode_pdf_text_or_ascii(desc));
    }
    if let Some([lo, hi]) = folder.free_ids {
        out.extend_from_slice(format!("/Free[{lo} {hi}]").as_bytes());
    } else if folder.id == 0 && all_folders.len() > 1 {
        let next_free = all_folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        out.extend_from_slice(format!("/Free[{next_free} 2147483646]").as_bytes());
    }
    out.extend_from_slice(format!("/ID {}", folder.id).as_bytes());
    if let Some(ref md) = folder.mod_date {
        out.extend_from_slice(b"/ModDate");
        out.extend_from_slice(&encode_pdf_literal_bytes(md.as_bytes()));
    }
    out.extend_from_slice(b"/Name");
    out.extend_from_slice(&encode_pdf_uf_string(&folder.name));
    if let Some(n) = next_sibling {
        out.extend_from_slice(format!("/Next {n} 0 R").as_bytes());
    }
    if let Some(pid) = folder.parent_id
        && let Some(&pobj) = obj_map.get(&pid)
    {
        out.extend_from_slice(format!("/Parent {pobj} 0 R").as_bytes());
    }
    out.extend_from_slice(b"/Type/Folder>>");
    out
}

fn build_schema_field_dict(field: &SchemaField) -> Vec<u8> {
    let mut out = Vec::from(b"<<".as_slice());
    if let Some(e) = field.editable {
        out.extend_from_slice(format!("/E {e}").as_bytes());
    }
    out.extend_from_slice(b"/N");
    out.extend_from_slice(&encode_pdf_text_or_ascii(&field.label));
    out.extend_from_slice(
        format!("/O {}/Subtype{}", field.order, encode_pdf_name(&field.subtype)).as_bytes(),
    );
    if let Some(v) = field.visible {
        out.extend_from_slice(format!("/V {v}").as_bytes());
    }
    out.extend_from_slice(b">>");
    out
}

fn build_ci_dict(file: &PortfolioFile) -> Vec<u8> {
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (k, v) in &file.custom_fields {
        let encoded = match v {
            CollectionValue::Text(s) => encode_pdf_text_or_ascii(s),
            CollectionValue::Date(s) => encode_pdf_literal_bytes(s.as_bytes()),
            CollectionValue::Number(n) => format_pdf_real(*n).into_bytes(),
        };
        entries.insert(k.clone(), encoded);
    }
    entries.insert("adobe:Order".into(), format_pdf_real(file.order).into_bytes());

    let mut out = Vec::from(b"<<".as_slice());
    for (k, val) in entries {
        out.extend_from_slice(encode_pdf_name(&k).as_bytes());
        if !val.starts_with(b"(")
            && !val.starts_with(b"<")
            && !val.starts_with(b"/")
            && !val.starts_with(b"[")
        {
            out.push(b' ');
        }
        out.extend_from_slice(&val);
    }
    out.extend_from_slice(b">>");
    out
}

fn build_info_dict(portfolio: &Portfolio) -> Vec<u8> {
    let m = &portfolio.metadata;
    let mut out = Vec::from(b"<</CreationDate".as_slice());
    out.extend_from_slice(&encode_pdf_literal_bytes(m.creation_date.as_bytes()));
    out.extend_from_slice(b"/Creator");
    out.extend_from_slice(&encode_pdf_text_or_ascii(&m.creator));
    out.extend_from_slice(b"/ModDate");
    out.extend_from_slice(&encode_pdf_literal_bytes(m.mod_date.as_bytes()));
    out.extend_from_slice(b"/Producer");
    out.extend_from_slice(&encode_pdf_text_or_ascii(&m.producer));
    out.extend_from_slice(b">>");
    out
}

fn build_xmp_metadata(portfolio: &Portfolio) -> Vec<u8> {
    let m = &portfolio.metadata;
    let mod_iso = pdf_date_to_iso8601(&m.mod_date);
    let create_iso = pdf_date_to_iso8601(&m.creation_date);
    let creator_xml = escape_xml(&m.creator);
    let producer_xml = escape_xml(&m.producer);

    let mut out = Vec::with_capacity(3200);
    out.extend_from_slice(b"<?xpacket begin=\"\xef\xbb\xbf\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n");
    let body = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Adobe XMP Core 9.1-c001 79.675d0f7, 2023/06/11-19:21:16        \">\n   <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n      <rdf:Description rdf:about=\"\"\n            xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n            xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n            xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\"\n            xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\n         <xmp:ModifyDate>{mod_iso}</xmp:ModifyDate>\n         <xmp:CreateDate>{create_iso}</xmp:CreateDate>\n         <xmp:MetadataDate>{mod_iso}</xmp:MetadataDate>\n         <xmp:CreatorTool>{creator_xml}</xmp:CreatorTool>\n         <dc:format>application/pdf</dc:format>\n         <xmpMM:DocumentID>{}</xmpMM:DocumentID>\n         <xmpMM:InstanceID>{}</xmpMM:InstanceID>\n         <pdf:Producer>{producer_xml}</pdf:Producer>\n      </rdf:Description>\n   </rdf:RDF>\n</x:xmpmeta>\n",
        m.document_id, m.instance_id
    );
    out.extend_from_slice(body.as_bytes());
    for _ in 0..20 {
        out.extend_from_slice(&[b' '; 100]);
        out.push(b'\n');
    }
    out.extend_from_slice(&[b' '; 27]);
    out.push(b'\n');
    out.extend_from_slice(b"<?xpacket end=\"w\"?>");
    out
}

pub fn pdf_date_to_iso8601(pdf_date: &str) -> String {
    let s = pdf_date.strip_prefix("D:").unwrap_or(pdf_date);
    if s.len() >= 14 {
        let y = &s[0..4];
        let mo = &s[4..6];
        let d = &s[6..8];
        let h = &s[8..10];
        let mi = &s[10..12];
        let sec = &s[12..14];
        let tz = &s[14..];
        let tz_fmt = if tz.is_empty() || tz == "Z" {
            "Z".to_string()
        } else if tz.len() >= 6 && (tz.starts_with('+') || tz.starts_with('-')) {
            let sign = &tz[0..1];
            let th = &tz[1..3];
            let tm = tz[3..].trim_matches('\'');
            let tm2 = if tm.len() >= 2 { &tm[0..2] } else { "00" };
            format!("{sign}{th}:{tm2}")
        } else {
            "Z".to_string()
        };
        return format!("{y}-{mo}-{d}T{h}:{mi}:{sec}{tz_fmt}");
    }
    pdf_date.to_string()
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn encode_pdf_text_or_ascii(s: &str) -> Vec<u8> {
    if s.is_ascii() {
        encode_pdf_literal_bytes(s.as_bytes())
    } else {
        encode_pdf_utf16be_literal(s)
    }
}

fn format_pdf_real(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn min_bytes_for(val: u64) -> usize {
    if val <= 0xFF {
        1
    } else if val <= 0xFFFF {
        2
    } else if val <= 0xFF_FFFF {
        3
    } else {
        4
    }
}

fn bit_width(val: u64) -> usize {
    if val == 0 {
        0
    } else {
        (64 - val.leading_zeros()) as usize
    }
}

struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    bits: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u64, count: usize) {
        for i in (0..count).rev() {
            let bit = ((val >> i) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits += 1;
            if self.bits == 8 {
                self.buf.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.cur <<= 8 - self.bits;
            self.buf.push(self.cur);
        }
        self.buf
    }
}

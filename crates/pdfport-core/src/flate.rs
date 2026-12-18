use crate::error::{PdfPortError, Result};
use zlib_rs::{
    InflateFlush, ReturnCode,
    c_api::z_stream,
    inflate::{InflateConfig, InflateStream, end as inflate_end, inflate, init as inflate_init},
};
#[cfg(target_arch = "wasm32")]
use zlib_rs::{
    DeflateFlush,
    deflate::{
        DeflateConfig, DeflateStream, Method, Strategy, deflate, end as deflate_end,
        init as deflate_init,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcrobatFlateProfile {
    /// Embedded file streams & cover sheet streams: `48 89` (level 6, wbits 12, memLevel 5, PARTIAL_FLUSH + FINISH).
    EmbeddedFile,
    /// Structure streams (ObjStm 1/8/9, XRef 10/74, Hint 148): `68 de` (level 9, wbits 14, memLevel 8, PARTIAL_FLUSH + FINISH).
    StructurePartial,
    /// Large ObjStm (ObjStm 46): `68 de` (level 9, wbits 14, memLevel 8, BLOCK + FINISH).
    StructureBlock,
}

/// Compress bytes using Adobe Acrobat Pro's exact zlib parameters & flush framing.
/// On native targets, uses classic madler zlib (`libz-sys`) for 100% byte-for-byte Acrobat parity.
/// On `wasm32`, uses pure-Rust `zlib-rs` with identical framing and window/memory parameters.
#[cfg(not(target_arch = "wasm32"))]
pub fn compress_acrobat(input: &[u8], profile: AcrobatFlateProfile) -> Result<Vec<u8>> {
    use std::ffi::c_int;

    let (level, window_bits, mem_level, pre_flush): (c_int, c_int, c_int, c_int) = match profile {
        AcrobatFlateProfile::EmbeddedFile => (6, 12, 5, libz_sys::Z_PARTIAL_FLUSH),
        AcrobatFlateProfile::StructurePartial => (9, 14, 8, libz_sys::Z_PARTIAL_FLUSH),
        AcrobatFlateProfile::StructureBlock => (9, 14, 8, libz_sys::Z_BLOCK),
    };

    let mut strm_uninit = std::mem::MaybeUninit::<libz_sys::z_stream>::zeroed();
    let strm_ptr = strm_uninit.as_mut_ptr();
    let rc = unsafe {
        libz_sys::deflateInit2_(
            strm_ptr,
            level,
            libz_sys::Z_DEFLATED,
            window_bits,
            mem_level,
            libz_sys::Z_DEFAULT_STRATEGY,
            libz_sys::zlibVersion(),
            std::mem::size_of::<libz_sys::z_stream>() as c_int,
        )
    };
    if rc != libz_sys::Z_OK {
        return Err(PdfPortError::Compression(format!("deflateInit2 failed: {rc}")));
    }

    let mut out = Vec::with_capacity(input.len() + 64);
    let mut chunk = [0u8; 16384];

    let res = (|| -> Result<Vec<u8>> {
        unsafe {
            (*strm_ptr).next_in = input.as_ptr() as *mut u8;
            (*strm_ptr).avail_in = input.len() as libz_sys::uInt;
        }

        loop {
            let (ret, produced, avail_in, avail_out) = unsafe {
                (*strm_ptr).next_out = chunk.as_mut_ptr();
                (*strm_ptr).avail_out = chunk.len() as libz_sys::uInt;
                let ret = libz_sys::deflate(strm_ptr, pre_flush);
                let produced = chunk.len() - (*strm_ptr).avail_out as usize;
                (ret, produced, (*strm_ptr).avail_in, (*strm_ptr).avail_out)
            };
            out.extend_from_slice(&chunk[..produced]);
            if ret == libz_sys::Z_OK {
                if avail_in == 0 && avail_out > 0 {
                    break;
                }
            } else if ret == libz_sys::Z_BUF_ERROR && avail_in == 0 {
                break;
            } else {
                return Err(PdfPortError::Compression(format!("deflate phase 1 failed: {ret}")));
            }
        }

        unsafe {
            (*strm_ptr).next_in = std::ptr::null_mut();
            (*strm_ptr).avail_in = 0;
        }
        loop {
            let (ret, produced) = unsafe {
                (*strm_ptr).next_out = chunk.as_mut_ptr();
                (*strm_ptr).avail_out = chunk.len() as libz_sys::uInt;
                let ret = libz_sys::deflate(strm_ptr, libz_sys::Z_FINISH);
                let produced = chunk.len() - (*strm_ptr).avail_out as usize;
                (ret, produced)
            };
            out.extend_from_slice(&chunk[..produced]);
            if ret == libz_sys::Z_STREAM_END {
                break;
            } else if ret != libz_sys::Z_OK {
                return Err(PdfPortError::Compression(format!("deflate finish failed: {ret}")));
            }
        }
        Ok(out)
    })();

    unsafe {
        libz_sys::deflateEnd(strm_ptr);
    }
    res
}

#[cfg(target_arch = "wasm32")]
pub fn compress_acrobat(input: &[u8], profile: AcrobatFlateProfile) -> Result<Vec<u8>> {
    let (level, window_bits, mem_level, pre_flush) = match profile {
        AcrobatFlateProfile::EmbeddedFile => (6, 12, 5, DeflateFlush::PartialFlush),
        AcrobatFlateProfile::StructurePartial => (9, 14, 8, DeflateFlush::PartialFlush),
        AcrobatFlateProfile::StructureBlock => (9, 14, 8, DeflateFlush::Block),
    };

    let config = DeflateConfig {
        level,
        method: Method::Deflated,
        window_bits,
        mem_level,
        strategy: Strategy::Default,
    };

    let mut strm = z_stream::default();
    let rc = deflate_init(&mut strm, config);
    if rc != ReturnCode::Ok {
        return Err(PdfPortError::Compression(format!("deflate_init failed: {rc:?}")));
    }

    let mut out = Vec::with_capacity(input.len() + 64);
    let mut chunk = [0u8; 16384];

    let res = (|| -> Result<Vec<u8>> {
        // Phase 1: feed all input with pre_flush (PartialFlush or Block).
        strm.next_in = input.as_ptr();
        strm.avail_in = input.len() as u32;

        loop {
            strm.next_out = chunk.as_mut_ptr();
            strm.avail_out = chunk.len() as u32;
            let ret = unsafe {
                let def_strm = DeflateStream::from_stream_mut(&mut strm)
                    .ok_or_else(|| PdfPortError::Compression("invalid deflate stream".into()))?;
                deflate(def_strm, pre_flush)
            };
            let produced = chunk.len() - strm.avail_out as usize;
            out.extend_from_slice(&chunk[..produced]);
            match ret {
                ReturnCode::Ok => {
                    if strm.avail_in == 0 && strm.avail_out > 0 {
                        break;
                    }
                }
                ReturnCode::BufError if strm.avail_in == 0 => break,
                other => {
                    return Err(PdfPortError::Compression(format!("deflate phase 1 failed: {other:?}")));
                }
            }
        }

        // Phase 2: finish stream with Z_FINISH.
        strm.next_in = std::ptr::null();
        strm.avail_in = 0;
        loop {
            strm.next_out = chunk.as_mut_ptr();
            strm.avail_out = chunk.len() as u32;
            let ret = unsafe {
                let def_strm = DeflateStream::from_stream_mut(&mut strm)
                    .ok_or_else(|| PdfPortError::Compression("invalid deflate stream".into()))?;
                deflate(def_strm, DeflateFlush::Finish)
            };
            let produced = chunk.len() - strm.avail_out as usize;
            out.extend_from_slice(&chunk[..produced]);
            match ret {
                ReturnCode::StreamEnd => break,
                ReturnCode::Ok => continue,
                other => {
                    return Err(PdfPortError::Compression(format!("deflate finish failed: {other:?}")));
                }
            }
        }

        Ok(out)
    })();

    unsafe {
        if let Some(def_strm) = DeflateStream::from_stream_mut(&mut strm) {
            let _ = deflate_end(def_strm);
        }
    }

    res
}

/// Decompress a standard zlib/FlateDecode stream.
pub fn decompress_flate(input: &[u8]) -> Result<Vec<u8>> {
    decompress_with_window_bits(input, 15)
}

/// Decompress a raw DEFLATE stream (RFC 1951, used inside ZIP / `.docx` archives).
pub fn decompress_raw_deflate(input: &[u8]) -> Result<Vec<u8>> {
    decompress_with_window_bits(input, -15)
}

fn decompress_with_window_bits(input: &[u8], window_bits: i32) -> Result<Vec<u8>> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let mut strm = z_stream::default();
    let rc = inflate_init(&mut strm, InflateConfig { window_bits });
    if rc != ReturnCode::Ok {
        return Err(PdfPortError::Compression(format!("inflate_init failed: {rc:?}")));
    }

    let mut out = Vec::with_capacity(input.len().saturating_mul(2).max(256));
    let mut chunk = [0u8; 32768];

    let res = (|| -> Result<Vec<u8>> {
        strm.next_in = input.as_ptr();
        strm.avail_in = input.len() as u32;

        loop {
            strm.next_out = chunk.as_mut_ptr();
            strm.avail_out = chunk.len() as u32;
            let ret = unsafe {
                let inf_strm = InflateStream::from_stream_mut(&mut strm)
                    .ok_or_else(|| PdfPortError::Compression("invalid inflate stream".into()))?;
                inflate(inf_strm, InflateFlush::NoFlush)
            };
            let produced = chunk.len() - strm.avail_out as usize;
            out.extend_from_slice(&chunk[..produced]);
            match ret {
                ReturnCode::StreamEnd => break,
                ReturnCode::Ok => {
                    if strm.avail_in == 0 && produced == 0 {
                        break;
                    }
                }
                ReturnCode::BufError if strm.avail_in == 0 && !out.is_empty() => break,
                other => {
                    return Err(PdfPortError::Compression(format!("inflate failed: {other:?}")));
                }
            }
        }
        Ok(out)
    })();

    unsafe {
        if let Some(inf_strm) = InflateStream::from_stream_mut(&mut strm) {
            let _ = inflate_end(inf_strm);
        }
    }

    res
}

/// Apply PNG Up predictor (Predictor = 12) used by Acrobat XRef streams.
pub fn encode_png_up(rows: &[u8], columns: usize) -> Result<Vec<u8>> {
    if columns == 0 || !rows.len().is_multiple_of(columns) {
        return Err(PdfPortError::InvalidArgument(format!(
            "rows len {} not divisible by columns {}",
            rows.len(),
            columns
        )));
    }
    let row_count = rows.len() / columns;
    let mut out = Vec::with_capacity(row_count * (columns + 1));
    let mut prev = vec![0u8; columns];
    for r in 0..row_count {
        let row = &rows[r * columns..(r + 1) * columns];
        out.push(2u8); // PNG Up filter byte
        for i in 0..columns {
            out.push(row[i].wrapping_sub(prev[i]));
        }
        prev.copy_from_slice(row);
    }
    Ok(out)
}

/// Undo PNG predictor (Predictors 10..=15) for PDF stream decoding.
pub fn decode_png_predictor(data: &[u8], columns: usize) -> Result<Vec<u8>> {
    let row_stride = columns + 1;
    if columns == 0 || !data.len().is_multiple_of(row_stride) {
        return Err(PdfPortError::InvalidPdf(format!(
            "PNG predicted stream length {} not divisible by {}",
            data.len(),
            row_stride
        )));
    }
    let row_count = data.len() / row_stride;
    let mut out = Vec::with_capacity(row_count * columns);
    let mut prev = vec![0u8; columns];
    let mut cur = vec![0u8; columns];

    for r in 0..row_count {
        let raw = &data[r * row_stride..(r + 1) * row_stride];
        let filter = raw[0];
        let src = &raw[1..];
        match filter {
            0 => cur.copy_from_slice(src),
            1 => {
                for i in 0..columns {
                    let left = if i > 0 { cur[i - 1] } else { 0 };
                    cur[i] = src[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..columns {
                    cur[i] = src[i].wrapping_add(prev[i]);
                }
            }
            3 => {
                for i in 0..columns {
                    let left = if i > 0 { cur[i - 1] as u16 } else { 0 };
                    let up = prev[i] as u16;
                    cur[i] = src[i].wrapping_add(((left + up) / 2) as u8);
                }
            }
            4 => {
                for i in 0..columns {
                    let a = if i > 0 { cur[i - 1] as i32 } else { 0 };
                    let b = prev[i] as i32;
                    let c = if i > 0 { prev[i - 1] as i32 } else { 0 };
                    let p = a + b - c;
                    let pa = (p - a).abs();
                    let pb = (p - b).abs();
                    let pc = (p - c).abs();
                    let pr = if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    };
                    cur[i] = src[i].wrapping_add(pr as u8);
                }
            }
            other => {
                return Err(PdfPortError::InvalidPdf(format!(
                    "unsupported PNG predictor filter {other}"
                )));
            }
        }
        out.extend_from_slice(&cur);
        prev.copy_from_slice(&cur);
    }
    Ok(out)
}

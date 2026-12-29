use flate2::{Compression, write::GzEncoder};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let assets = [
        ("web/index.html", "index.html.gz"),
        ("web/theme-init.js", "theme-init.js.gz"),
        ("web/styles.css", "styles.css.gz"),
        ("web/app.js", "app.js.gz"),
        ("web/js-portfolio.js", "js-portfolio.js.gz"),
        ("web/vendor/pdf.min.js", "pdf.min.js.gz"),
        ("web/vendor/pdf.worker.min.js", "pdf.worker.min.js.gz"),
        ("web/pkg/pdfport_wasm.js", "pdfport_wasm.js.gz"),
        ("web/pkg/pdfport_wasm_bg.wasm", "pdfport_wasm_bg.wasm.gz"),
    ];

    for (src_rel, dst_name) in assets {
        let src_path = root.join(src_rel);
        println!("cargo:rerun-if-changed={}", src_path.display());
        compress_file(&src_path, &out_dir.join(dst_name));
    }
}

fn compress_file(src: &Path, dst: &Path) {
    let raw = fs::read(src).unwrap_or_else(|e| panic!("failed to read {}: {e}", src.display()));
    let mut encoder = GzEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::best());
    encoder.write_all(&raw).expect("gzip write");
    let compressed = encoder.finish().expect("gzip finish");
    fs::write(dst, compressed).unwrap_or_else(|e| panic!("failed to write {}: {e}", dst.display()));
}

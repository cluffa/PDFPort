# PdfPort

**PdfPort** is a Rust + WebAssembly library, CLI, and 100% client-side web application for viewing, editing, inspecting, and generating **byte-exact Adobe Acrobat Pro PDF Portfolios**.

- **Live Web App (GitHub Pages):** https://cluffa.com/PDFPort/
- **Desktop & CLI Downloads:** [GitHub Releases](https://github.com/cluffa/PDFPort/releases) (`PdfPort-windows-x86_64.exe`, macOS, and Linux)
- **Privacy:** Runs 100% locally in WebAssembly or as a standalone desktop app—your files never leave your machine.

## Architecture

- **`crates/pdfport-core`** — Pure Rust core engine:
  - Low-level PDF 1.7 parser supporting classic and PNG-predicted `/XRef` streams, `/ObjStm` compressed object streams, `/FlateDecode`, and full raw object inspection.
  - High-level `Portfolio` domain model covering `/Collection`, `/Schema`, flat and nested `/Folders` (with folder `/CI`s and `/Free` ranges), `/Names -> /EmbeddedFiles`, `/Filespec` (including macOS MacRoman `/F`, PDFDocEncoding/UTF-16BE `/UF`, and `/Thumb` streams), MD5 `/CheckSum`, MIME `/Subtype`, and XMP/Info metadata.
  - Deterministic linearized Adobe Acrobat Pro serializer replicating Acrobat Pro DC (`26.003.22210`) byte-for-byte—including `/Linearized` header padding, Annex F + ExtensionLevel 3 Hint Streams (`/S`, `/C`, `/B`, `/I`), PNG Up predicted `/XRef` streams, exact zlib window/memory/flush framing, and Acrobat's cover sheet template.
  - Built-in pure-Rust image-to-PDF converter (JPEG `/DCTDecode` passthrough; lossless `/FlateDecode` + alpha `/SMask` for PNG, GIF, BMP, TIFF, and WebP) and automatic unpacking of incoming PDF Portfolios on add/create.
- **`crates/pdfport-gui`** — Standalone portable native desktop GUI app (`PdfPort` / `PdfPort.exe`) bundling the Excel-styled web UI + WASM engine inside a native OS WebView (`wry` / `tao`, WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux) with native Save dialogs.
- **`crates/pdfport-cli`** — Native CLI (`pdfport`) for inspecting, listing, extracting, creating, editing (`add`, `remove`, `rename`, `mkdir`), and byte-verifying PDF Portfolios.
- **`crates/pdfport-wasm`** — `wasm-bindgen` bindings compiling `pdfport-core` to WebAssembly (`web/pkg/`).
- **`web/`** — Client-side browser app for viewing, previewing embedded PDFs and images, managing folders/files/metadata, inspecting raw PDF objects, and exporting Acrobat-compatible `.pdf` Portfolios.

## Quick Start

### Run Tests (including 100% Byte-Exact Acrobat Parity)

```bash
cargo test --workspace
```

### CLI Usage

```bash
# Inspect a PDF Portfolio (add --objects for the full indirect object table)
cargo run -p pdfport-cli -- inspect fixtures/NestedFoldersUI.pdf

# List embedded files
cargo run -p pdfport-cli -- list fixtures/NestedFoldersUI.pdf

# Extract all files (preserving nested folders)
cargo run -p pdfport-cli -- extract fixtures/NestedFoldersUI.pdf --out ./extracted

# Create a new PDF Portfolio (converts JPG/PNG/GIF/BMP/TIFF/WebP to PDF by default)
cargo run -p pdfport-cli -- create --out my_portfolio.pdf fixtures/images_jpg_png/*

# Or keep images in their native formats instead of converting to PDF
cargo run -p pdfport-cli -- create --no-convert-images --out my_portfolio.pdf fixtures/images_jpg_png/*

# Add, rename, remove, or create subfolders
cargo run -p pdfport-cli -- mkdir my_portfolio.pdf "2026 Claims"
cargo run -p pdfport-cli -- add my_portfolio.pdf --folder 1 path/to/file.pdf
cargo run -p pdfport-cli -- rename my_portfolio.pdf old.pdf new.pdf
cargo run -p pdfport-cli -- remove my_portfolio.pdf unwanted.pdf

# Verify byte-for-byte parity against an Acrobat reference file
cargo run -p pdfport-cli -- verify generated.pdf fixtures/NestedFoldersUI.pdf
```

### Build & Run the Web App Locally

```bash
# Build WebAssembly bindings
wasm-pack build crates/pdfport-wasm --target web --out-dir ../../web/pkg --release

# Serve locally
python3 -m http.server 8787
# Open http://127.0.0.1:8787/web/
```

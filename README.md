# PdfPort

**PdfPort** is a minimalist, viewer-first, 100% client-side **PDF & Adobe PDF Portfolio viewer and editor** built with Rust + WebAssembly.

- **Live Web Viewer (GitHub Pages):** https://cluffa.com/PDFPort/
- **Browser Extension (Default Browser PDF Viewer):** Download directly from the webpage via **Default Viewer → Download Extension (.zip)** or [GitHub Releases](https://github.com/cluffa/PDFPort/releases)
- **Desktop & CLI Downloads:** [GitHub Releases](https://github.com/cluffa/PDFPort/releases) (`PdfPort-windows-x86_64.exe`, macOS, and Linux)
- **Privacy:** Runs 100% locally in WebAssembly—your files never leave your machine.

## Viewer-First Experience

PdfPort opens directly into a **clean, minimalist viewing interface** with no sample PDF auto-loaded:

- **Minimalist Viewer (Default):** Open a local PDF/Portfolio, paste a URL, or drag and drop any `.pdf` anywhere onto the window. Regular PDFs fill the entire viewport with page thumbnails, bookmarks, zoom, and pan controls; multi-file Adobe PDF Portfolios automatically show a slim collapsible **Files** drawer.
- **One-Click Edit Mode:** Click **Edit** (or press `E`) at any time to reveal the full **PDF Portfolio Studio** (folder tree, drag-to-reorder spreadsheet table, image & Word `.docx` conversion, metadata editor, `/Schema` & Raw PDF Object inspector, and byte-exact Acrobat Pro Portfolio export). Click **Viewer** to return to the minimalist reader instantly without losing scroll position or zoom.
- **Automatic Pure-JS Viewer-Only Fallback:** All UI buttons wire up before WebAssembly loads. If WebAssembly is disabled or blocked (for example, by Microsoft Edge Enhanced Security Mode or a corporate network policy), or if you append `?js=1`, PdfPort automatically switches to **Pure-JS Viewer-Only Mode**—hiding the editor controls and viewing both regular PDFs and read-only Adobe PDF Portfolios using pure JavaScript (`PDF.js` + embedded attachments) with zero dead buttons.

## Set as Default Browser PDF Viewer (No App Creation)

Browsers do not allow a plain webpage to silently replace their built-in PDF viewer, and PdfPort intentionally avoids PWA "Install as App" creation. Instead, click **Default Viewer** in the top bar for three streamlined, zero-app-creation options:

### 1. Browser Extension — Automatic Default PDF Viewer (Recommended)

Works directly inside normal browser tabs in **Chrome, Edge, Brave, Opera, Vivaldi, and Firefox 121+** with no desktop or PWA app installed:

- Automatically opens `.pdf` links and dynamic `Content-Type: application/pdf` responses in PdfPort.
- Bundles the full WASM viewer offline inside the extension, so it works offline, on authenticated/intranet sites, and with **zero CORS restrictions**.
- Supports local `file:///*.pdf` files once **Allow access to file URLs** is enabled.
- Includes a toolbar popup to pause/resume interception, right-click **"Open in PdfPort"** context menus, and an **Original** button (`#pdfport-bypass=1`) to fall back to the browser's built-in PDF viewer whenever needed.

**Install directly from the webpage:**
1. Open PdfPort and click **Default Viewer → Download Extension (.zip)** (downloads `pdfport-extension.zip`).
2. Unzip `pdfport-extension.zip`.
3. Open `chrome://extensions` (or `edge://extensions`), enable **Developer mode**, and click **Load unpacked** on the unzipped folder. *(Firefox 121+: open `about:debugging#/runtime/this-firefox` → **Load Temporary Add-on** → select `manifest.json`.)*
4. *(Optional, for local PDFs)* Click **Details** on PdfPort and enable **Allow access to file URLs**.

See [extension/README.md](extension/README.md) for full browser-by-browser instructions and [extension/CHROMEWEBSTORE.md](extension/CHROMEWEBSTORE.md) for store publishing metadata.

### 2. One-Click Bookmarklet (Zero Install)

Open **Default Viewer** in PdfPort and drag **↗ Open in PdfPort** to your browser's Bookmarks Bar. Whenever you are viewing a PDF tab, click the bookmark to open it immediately in PdfPort.

### 3. Direct Viewer Links (`?url=…`) & Drag-and-Drop

- Pass any publicly accessible PDF URL directly to the viewer:
  `https://cluffa.com/PDFPort/?url=https://example.com/document.pdf`
- Append `?mode=edit` (or `#edit`) to open directly in the full Portfolio Editor.
- Append `?js=1` to force **Pure-JS Viewer-Only Mode** (zero WebAssembly).
- Drag and drop any `.pdf` file anywhere onto the PdfPort window to view it immediately.

> **Note on CORS:** When using `?url=` or the bookmarklet on the plain webpage, browsers block cross-origin fetches if the remote server does not send `Access-Control-Allow-Origin` headers. Use **Option 1 (Browser Extension)** to open PDFs on any website or intranet without CORS restrictions.

## Architecture

- **`crates/pdfport-core`** — Pure Rust core engine:
  - Low-level PDF 1.7 parser supporting classic and PNG-predicted `/XRef` streams, `/ObjStm` compressed object streams, `/FlateDecode`, and full raw object inspection.
  - High-level `Portfolio` domain model covering `/Collection`, `/Schema`, flat and nested `/Folders` (with folder `/CI`s and `/Free` ranges), `/Names -> /EmbeddedFiles`, `/Filespec` (including macOS MacRoman `/F`, PDFDocEncoding/UTF-16BE `/UF`, and `/Thumb` streams), MD5 `/CheckSum`, MIME `/Subtype`, and XMP/Info metadata.
  - Deterministic linearized Adobe Acrobat Pro serializer replicating Acrobat Pro DC (`26.003.22210`) byte-for-byte—including `/Linearized` header padding, Annex F + ExtensionLevel 3 Hint Streams (`/S`, `/C`, `/B`, `/I`), PNG Up predicted `/XRef` streams, exact zlib window/memory/flush framing, and Acrobat's cover sheet template.
  - Built-in pure-Rust image-to-PDF and Word (`.docx`) converter and automatic unpacking of incoming PDF Portfolios on add/create.
- **`web/`** — Viewer-first client-side browser interface (minimalist PDF reader + one-click full Portfolio Studio editor).
- **`extension/`** — Manifest V3 browser extension (Chrome, Edge, Brave, Firefox 121+) that makes PdfPort your default in-browser PDF viewer without creating a standalone desktop or PWA app.
- **`crates/pdfport-gui`** — Optional standalone portable native desktop GUI app (`PdfPort` / `PdfPort.exe`) bundling the web UI + WASM engine inside a native OS WebView (`wry` / `tao`).
- **`crates/pdfport-cli`** — Native CLI (`pdfport`) for inspecting, listing, extracting, creating, editing (`add`, `remove`, `rename`, `mkdir`), and byte-verifying PDF Portfolios.
- **`crates/pdfport-wasm`** — `wasm-bindgen` bindings compiling `pdfport-core` to WebAssembly (`web/pkg/`).

## Quick Start

### Run Tests (including 100% Byte-Exact Acrobat Parity)

```bash
cargo test --workspace
```

### Build & Run the Web App Locally

```bash
# Build WebAssembly bindings
wasm-pack build crates/pdfport-wasm --target web --out-dir ../../web/pkg --release

# Optional: build the self-contained offline browser extension (.zip)
./scripts/package_extension.sh --out web/pdfport-extension.zip

# Serve locally
python3 -m http.server 8787
# Open http://127.0.0.1:8787/web/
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

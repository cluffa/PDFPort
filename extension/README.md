# PdfPort Browser Extension

Use **PdfPort** as your default in-browser PDF and Adobe PDF Portfolio viewer in **Chrome, Edge, Brave, Opera, Vivaldi, and Firefox (121+)**—entirely inside normal browser tabs, with **no desktop app or PWA installation required**.

## Features

- **Automatic PDF interception:** Opens `.pdf` links and URLs that serve `Content-Type: application/pdf` directly in PdfPort's minimalist viewer.
- **100% offline & zero CORS limits:** Packaged builds bundle the complete Rust/WASM engine and PDF.js viewer inside the extension, so it works offline, on authenticated intranet portals, and on any website regardless of CORS headers.
- **Local `file://` PDF support:** Enable **Allow access to file URLs** in your browser's extension settings to view local PDFs opened in browser tabs.
- **Viewer-first with one-click Edit (and Pure-JS Fallback):** Every PDF opens in the distraction-free viewer; click **Edit** (or press `E`) whenever you need to manage embedded portfolio files, folders, metadata, or export a new Acrobat-compatible PDF Portfolio. If WebAssembly is disabled by browser or enterprise policy, the viewer automatically runs in **Pure-JS Viewer-Only Mode** for both regular PDFs and read-only PDF Portfolios.
- **Easy pause & bypass:** Toggle PdfPort on/off anytime from the toolbar popup, or click **Original** in the viewer bar (appends `#pdfport-bypass=1`) to open a single PDF in your browser's built-in viewer.
- **Right-click context menus:** Right-click any link or page to choose **Open link in PdfPort** or **Open this PDF in PdfPort**.

## Installation

### Option A: Download directly from the PdfPort webpage (Recommended)

1. Open [https://cluffa.com/PDFPort/](https://cluffa.com/PDFPort/) and click **Default Viewer → Download Extension (.zip)** (or download `pdfport-extension.zip` from [GitHub Releases](https://github.com/cluffa/PDFPort/releases)).
2. Unzip `pdfport-extension.zip` to a permanent folder on your computer (for example, `Documents/pdfport-extension`).
3. Load the unpacked folder in your browser:
   - **Chrome:** Open `chrome://extensions`, toggle **Developer mode** (top right), click **Load unpacked**, and select the unzipped folder.
   - **Microsoft Edge:** Open `edge://extensions`, toggle **Developer mode** (left sidebar), click **Load unpacked**, and select the unzipped folder.
   - **Brave / Vivaldi / Opera:** Open `brave://extensions` (or `vivaldi://extensions` / `opera://extensions`), enable **Developer mode**, and click **Load unpacked**.
   - **Firefox (121+):** Open `about:debugging#/runtime/this-firefox`, click **Load Temporary Add-on…**, and select `manifest.json` inside the unzipped folder. *(For permanent Firefox installation without Developer Edition/Nightly, sign the zip via addons.mozilla.org.)*
4. *(Optional, for local `file://` PDFs in Chromium browsers)* On the extension card, click **Details** and enable **Allow access to file URLs**.

### Option B: Build & package from source

```bash
# 1. Compile the Rust/WASM core into web/pkg/
wasm-pack build crates/pdfport-wasm --target web --out-dir ../../web/pkg --release

# 2. Assemble the self-contained offline extension zip & unpacked directory
./scripts/package_extension.sh --out dist/pdfport-extension.zip --stage-dir dist/pdfport-extension
```

Then load `dist/pdfport-extension` via **Load unpacked** as shown above.

> **Developer note:** If you load the raw `extension/` directory directly from this repository without running `package_extension.sh` (so `viewer/index.html` is absent), the extension automatically falls back to redirecting PDFs to `https://cluffa.com/PDFPort/?url=...`. Running `package_extension.sh` after `wasm-pack` bundles `viewer/` inside the extension for 100% offline, CORS-free, and `file://` viewing.

## Permissions Explained

PdfPort collects **zero data** and makes **zero telemetry or external server requests**. Every PDF is processed strictly on your device.

| Permission | Why it is needed |
|---|---|
| `tabs` | Read the navigating tab's URL to detect `.pdf` navigations and redirect the tab to PdfPort's local viewer. |
| `webRequest` | Observe `Content-Type: application/pdf` headers on top-level page loads (for URLs that do not end in `.pdf`, without hijacking `Content-Disposition: attachment` downloads). |
| `storage` | Persist your on/off toggle (`chrome.storage.local`) and cache the viewer URL during a browser session (`chrome.storage.session`). |
| `contextMenus` | Provide right-click **"Open link in PdfPort"** and **"Open this PDF in PdfPort"** menu actions. |
| `http://*/*`, `https://*/*` | Required to observe `Content-Type: application/pdf` response headers and fetch PDF bytes directly into the local viewer without cross-origin (CORS) errors. |
| `content_security_policy` (`'wasm-unsafe-eval'`) | Allows the bundled local Rust/WebAssembly PDF Portfolio engine (`pdfport_wasm_bg.wasm`) to run inside the extension viewer page. |

## Alternative Zero-Install Options

If you cannot or prefer not to install a browser extension, PdfPort also provides two zero-install options inside the **Default Viewer** dialog on the webpage:

1. **One-Click Bookmarklet:** Drag **↗ Open in PdfPort** to your Bookmarks Bar and click it on any PDF tab.
2. **Direct Viewer URL:** Open any public PDF by navigating to `https://cluffa.com/PDFPort/?url=<encoded-pdf-url>`.

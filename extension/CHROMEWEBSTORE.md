# Chrome Web Store Listing — PdfPort — Minimalist PDF & Portfolio Viewer

> Last Updated: 2026-12-29

## Store Listing

**Extension Name** [REQUIRED]
PdfPort — Minimalist PDF & Portfolio Viewer

**Short Description** [REQUIRED]
Open PDFs and Adobe PDF Portfolios directly in your browser with a clean, offline local viewer and one-click portfolio editing.

**Detailed Description** [REQUIRED]
View regular PDFs and Adobe PDF Portfolios directly in your browser tabs with a calm, minimalist reader — and switch to full portfolio editing with a single click.

Key features:
Minimalist viewer-first reading with page thumbnails, bookmarks, smooth zoom, and pan
Full support for Adobe PDF Portfolios (browse embedded files and nested folders right inside your browser)
One-click Edit mode to add, reorder, rename, or remove embedded files, convert images and Word (.docx) files, and export Acrobat-compatible PDF Portfolios
Works offline and on authenticated or intranet websites without cross-origin restrictions
Supports local file:// PDFs when "Allow access to file URLs" is enabled
Right-click any link or page to open it directly in PdfPort
Pause interception anytime from the toolbar popup or open any document in the browser's built-in viewer with one click

How to use:
1. Install PdfPort and click any PDF link on the web — it opens automatically in PdfPort's clean viewer.
2. For multi-file Adobe PDF Portfolios, browse embedded documents from the collapsible Files drawer.
3. Click Edit in the top bar whenever you want to modify files, folders, or metadata and export a new PDF Portfolio.
4. Optional: Open PdfPort's extension details page and turn on "Allow access to file URLs" to open local PDFs in PdfPort as well.

Privacy and local processing:
PdfPort runs 100% locally on your device. It does not upload documents, collect browsing history, track usage, or send data to any external server.

Support and source code:
Source code and issue tracking are available at https://github.com/cluffa/PDFPort.

**Category** [REQUIRED]
Productivity

**Single Purpose** [REQUIRED]
Replaces the browser's PDF viewer with PdfPort's local PDF and Adobe PDF Portfolio viewer and editor.

**Primary Language** [REQUIRED]
English

## Graphics & Assets

| Asset | Dimensions | Status | Filename |
|---|---|---|---|
| Store Icon [REQUIRED] | 128×128 PNG | ✅ Ready | `extension/icons/icon-128.png` |
| Screenshot 1 [REQUIRED] | 1280×800 or 640×400 | ⬜ Not created | Minimalist PDF viewer view |
| Screenshot 2 [RECOMMENDED] | 1280×800 or 640×400 | ⬜ Not created | Multi-file PDF Portfolio drawer view |
| Screenshot 3 [RECOMMENDED] | 1280×800 or 640×400 | ⬜ Not created | One-click full Portfolio Editor view |
| Screenshot 4 | 1280×800 or 640×400 | ⬜ Not created | Toolbar popup toggle & file:// status |
| Small Promo Tile [RECOMMENDED] | 440×280 | ⬜ Not created | |

### Screenshot Notes
- Screenshot 1: Clean minimalist viewer displaying a PDF with the Pages thumbnail sidebar open and the prominent **Edit** button visible in the slim header.
- Screenshot 2: Viewing a multi-file Adobe PDF Portfolio with the collapsible left **Portfolio Files** drawer open.
- Screenshot 3: Clicking **Edit** to show the full 3-pane Portfolio Studio UI.
- Screenshot 4: Clicking the extension toolbar icon to show the On/Off toggle and local `file://` status card.

## Permissions Justification

| Permission | Type | Justification |
|---|---|---|
| `tabs` | permissions | Reads the URL of tabs navigating to `.pdf` files and redirects those tabs to the extension's bundled local PDF viewer page, or opens the active tab in PdfPort when requested by the user. |
| `webRequest` | permissions | Observes `Content-Type: application/pdf` response headers on top-level navigations (`main_frame`) so PDFs served from URLs without a `.pdf` filename extension are also opened in PdfPort (while leaving `Content-Disposition: attachment` downloads untouched). |
| `storage` | permissions | Persists the user's on/off toggle for automatic PDF interception across browser restarts and caches the viewer URL for the current session. |
| `contextMenus` | permissions | Adds "Open link in PdfPort" and "Open this PDF in PdfPort" options to the browser's right-click menu. |
| `http://*/*`, `https://*/*` | host_permissions | Needed because users open PDF documents from arbitrary websites across the web; grants observational access to `Content-Type: application/pdf` response headers and lets the local extension viewer page fetch the PDF bytes directly for rendering without cross-origin (CORS) blocks. |

## Privacy & Data Use

### Data Collection

**Does the extension collect user data?** No

### Data Use Certification
- [x] Data is NOT sold to third parties
- [x] Data is NOT used for purposes unrelated to the extension's core functionality
- [x] Data is NOT used for creditworthiness or lending purposes

## Privacy Policy

**Privacy Policy URL** [REQUIRED]
Host a static privacy policy page (for example at `https://cluffa.com/PDFPort/privacy.html` or in the GitHub repository) stating:
> PdfPort processes all PDF files 100% locally in your browser. The extension does not collect, store remotely, transmit, or share any personal data, browsing history, or document contents. Settings (such as enabling or pausing automatic PDF viewing) are stored only locally in your browser.

## Distribution

**Visibility**: Public
**Regions**: All regions

## Developer Info

**Publisher Name** [REQUIRED]
cluffa

**Contact Email** [REQUIRED]
(Add publisher support email before submission)

**Support URL / Email** [RECOMMENDED]
https://github.com/cluffa/PDFPort/issues

**Homepage URL** [RECOMMENDED]
https://cluffa.com/PDFPort/

## Version History

| Version | Date | Changes | Status |
|---|---|---|---|
| 0.2.0 | 2026-12-29 | Initial Manifest V3 release: minimalist viewer-first PDF & Adobe PDF Portfolio browser viewer, automatic web & local `file://` PDF interception, context menus, toolbar toggle, and one-click Edit mode. | Draft |

## Review Notes

### Known Issues / Limitations
- Package the store upload ZIP using `./scripts/package_extension.sh` (after running `wasm-pack build crates/pdfport-wasm --target web --out-dir ../../web/pkg --release`) so the ZIP contains the offline `viewer/` bundle and excludes `.git/`, `CHROMEWEBSTORE.md`, and `README.md`.
- Once published on the Chrome Web Store, you can link the **Download Extension** button in `web/index.html` directly to the Chrome Web Store / Edge Add-ons / Firefox AMO listing URLs in addition to the `.zip` download.

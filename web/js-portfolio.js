// Pure-JavaScript read-only PDF & Adobe PDF Portfolio reader powered by PDF.js.
// Used automatically whenever WebAssembly is unavailable or blocked (viewer-only mode).

function quickContentHash(bytes) {
  let h = 0x811c9dc5;
  const step = Math.max(1, Math.floor(bytes.length / 4096));
  for (let i = 0; i < bytes.length; i += step) {
    h ^= bytes[i];
    h = Math.imul(h, 0x01000193);
  }
  return `${(h >>> 0).toString(16).padStart(8, "0")}${bytes.length.toString(16)}`;
}

function bytesContainAscii(bytes, needle) {
  const nLen = needle.length;
  if (nLen === 0 || bytes.length < nLen) return false;
  const first = needle.charCodeAt(0);
  const limit = bytes.length - nLen;
  outer: for (let i = 0; i <= limit; i++) {
    if (bytes[i] !== first) continue;
    for (let j = 1; j < nLen; j++) {
      if (bytes[i + j] !== needle.charCodeAt(j)) continue outer;
    }
    return true;
  }
  return false;
}

function isPdfBytes(bytes) {
  const limit = Math.min(bytes.length - 5, 1024);
  for (let i = 0; i <= limit; i++) {
    if (
      bytes[i] === 0x25 &&
      bytes[i + 1] === 0x50 &&
      bytes[i + 2] === 0x44 &&
      bytes[i + 3] === 0x46 &&
      bytes[i + 4] === 0x2d
    ) {
      return true;
    }
  }
  return false;
}

function detectMimeType(filename, bytes) {
  if (bytes && bytes.length >= 5) {
    if (isPdfBytes(bytes)) return "application/pdf";
    if (
      bytes.length >= 8 &&
      bytes[0] === 0x89 &&
      bytes[1] === 0x50 &&
      bytes[2] === 0x4e &&
      bytes[3] === 0x47
    ) {
      return "image/png";
    }
    if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
      return "image/jpeg";
    }
    if (bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) {
      return "image/gif";
    }
    if (
      bytes.length >= 12 &&
      bytes[0] === 0x52 &&
      bytes[1] === 0x49 &&
      bytes[2] === 0x46 &&
      bytes[3] === 0x46 &&
      bytes[8] === 0x57 &&
      bytes[9] === 0x45 &&
      bytes[10] === 0x42 &&
      bytes[11] === 0x50
    ) {
      return "image/webp";
    }
    if (bytes[0] === 0x42 && bytes[1] === 0x4d) {
      return "image/bmp";
    }
  }

  const lower = String(filename || "").toLowerCase();
  if (lower.endsWith(".pdf")) return "application/pdf";
  if (lower.endsWith(".png")) return "image/png";
  if (lower.endsWith(".jpg") || lower.endsWith(".jpeg")) return "image/jpeg";
  if (lower.endsWith(".gif")) return "image/gif";
  if (lower.endsWith(".webp")) return "image/webp";
  if (lower.endsWith(".bmp")) return "image/bmp";
  if (lower.endsWith(".svg")) return "image/svg+xml";
  if (lower.endsWith(".tif") || lower.endsWith(".tiff")) return "image/tiff";
  if (lower.endsWith(".txt") || lower.endsWith(".log")) return "text/plain";
  if (lower.endsWith(".csv")) return "text/csv";
  if (lower.endsWith(".md")) return "text/markdown";
  if (lower.endsWith(".html") || lower.endsWith(".htm")) return "text/html";
  if (lower.endsWith(".json")) return "application/json";
  if (lower.endsWith(".xml")) return "application/xml";
  if (lower.endsWith(".docx")) {
    return "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  }
  if (lower.endsWith(".xlsx")) {
    return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
  }
  if (lower.endsWith(".pptx")) {
    return "application/vnd.openxmlformats-officedocument.presentationml.presentation";
  }
  return "application/octet-stream";
}

function parseFolderPrefix(rawKey, fallbackName) {
  const keyMatch = String(rawKey || "").match(/^<(\d+)>(.*)$/);
  const folderId = keyMatch ? parseInt(keyMatch[1], 10) : 0;
  let cleanName = String(fallbackName || (keyMatch ? keyMatch[2] : rawKey) || "attachment");
  const nameMatch = cleanName.match(/^<\d+>(.*)$/);
  if (nameMatch && nameMatch[1]) {
    cleanName = nameMatch[1];
  }
  // Strip any path segments if present
  const slashIdx = Math.max(cleanName.lastIndexOf("/"), cleanName.lastIndexOf("\\"));
  if (slashIdx >= 0 && slashIdx < cleanName.length - 1) {
    cleanName = cleanName.slice(slashIdx + 1);
  }
  return { folderId: Number.isFinite(folderId) ? folderId : 0, cleanName };
}

// Best-effort extraction of folder display names from uncompressed PDF /Folders dictionaries.
function extractFolderNamesFromPdfBytes(bytes) {
  const map = new Map();
  try {
    // Decode as latin1 so byte offsets align 1:1 with characters
    const text = new TextDecoder("latin1").decode(bytes);
    const folderRe = /\/Type\s*\/Folder\b[\s\S]{0,600}?>>/g;
    let m;
    while ((m = folderRe.exec(text)) !== null) {
      const dict = m[0];
      const idMatch = dict.match(/\/ID\s+(\d+)/);
      if (!idMatch) continue;
      const id = parseInt(idMatch[1], 10);
      if (!Number.isFinite(id) || id === 0) continue;

      let name = null;
      const parenMatch = dict.match(/\/Name\s*\(([^)\\]*(?:\\.[^)\\]*)*)\)/);
      if (parenMatch) {
        name = parenMatch[1]
          .replace(/\\([()\\])/g, "$1")
          .replace(/\\n/g, " ")
          .trim();
      } else {
        const hexMatch = dict.match(/\/Name\s*<([0-9a-fA-F\s]+)>/);
        if (hexMatch) {
          const hex = hexMatch[1].replace(/\s+/g, "");
          if (hex.toUpperCase().startsWith("FEFF") && hex.length >= 4) {
            let s = "";
            for (let i = 4; i + 3 < hex.length; i += 4) {
              s += String.fromCharCode(parseInt(hex.slice(i, i + 4), 16));
            }
            name = s.trim();
          }
        }
      }
      if (name) {
        map.set(id, name);
      }
    }
  } catch {
    // ignore heuristic parse errors
  }
  return map;
}

async function looksLikePortfolioCoverSheet(pdfDoc) {
  try {
    if (pdfDoc.numPages !== 1) return false;
    const page = await pdfDoc.getPage(1);
    const content = await page.getTextContent();
    const joined = content.items.map((it) => it.str || "").join(" ").toLowerCase();
    return joined.includes("pdf portfolio") || joined.includes("open this pdf portfolio");
  } catch {
    return false;
  }
}

export class JsPortfolio {
  constructor(stateObj, fileBytesMap) {
    this.isReadOnly = true;
    this._state = stateObj;
    this._bytes = fileBytesMap;
  }

  static empty() {
    return new JsPortfolio(
      {
        view_mode: "D",
        initial_document: null,
        sort_keys: [],
        folders: [{ id: 0, name: "", parent_id: null }],
        schema: [],
        files: [],
        metadata: {
          creator: "",
          producer: "",
          creation_date: "",
          mod_date: "",
          document_id: "",
          instance_id: "",
          trailer_id: ["", ""],
        },
      },
      new Map()
    );
  }

  static async fromBytes(pdfjsLib, rawBytes, filename = "Document.pdf") {
    const data = rawBytes instanceof Uint8Array ? rawBytes : new Uint8Array(rawBytes);
    if (!isPdfBytes(data)) {
      throw new Error("File is not a valid PDF document");
    }

    const loadingTask = pdfjsLib.getDocument({
      data: data.slice(),
      isEvalSupported: false,
    });
    const pdfDoc = await loadingTask.promise;

    try {
      const attachments = await pdfDoc.getAttachments();
      const attEntries = attachments ? Object.entries(attachments) : [];
      const hasCollectionMarker = bytesContainAscii(data, "/Collection");
      const hasFolderKeyPrefix = attEntries.some(([k]) => /^<\d+>/.test(k));
      const isPortfolio =
        attEntries.length > 0 &&
        (hasCollectionMarker || hasFolderKeyPrefix || (await looksLikePortfolioCoverSheet(pdfDoc)));

      const files = [];
      const bytesMap = new Map();
      const folderIds = new Set([0]);
      const folderNameHints = isPortfolio ? extractFolderNamesFromPdfBytes(data) : new Map();

      if (isPortfolio) {
        let idx = 0;
        for (const [rawKey, att] of attEntries) {
          const content =
            att.content instanceof Uint8Array ? att.content : new Uint8Array(att.content || []);
          const { folderId, cleanName } = parseFolderPrefix(rawKey, att.filename);
          folderIds.add(folderId);
          const uniqueKey = bytesMap.has(rawKey) ? `${rawKey}#${idx}` : rawKey;
          const mime = detectMimeType(cleanName, content);
          bytesMap.set(uniqueKey, content);
          files.push({
            key: uniqueKey,
            name: cleanName,
            folder_id: folderId,
            description: att.description || "",
            mime_type: mime,
            creation_date: "",
            mod_date: "",
            order: idx,
            size: content.length,
            compressed_size: null,
            md5_checksum: quickContentHash(content),
          });
          idx++;
        }
      } else {
        // Regular PDF (optionally with standard PDF attachments listed alongside)
        const mainName = filename || "Document.pdf";
        const mainKey = mainName;
        bytesMap.set(mainKey, data);
        files.push({
          key: mainKey,
          name: mainName,
          folder_id: 0,
          description: "",
          mime_type: "application/pdf",
          creation_date: "",
          mod_date: "",
          order: 0,
          size: data.length,
          compressed_size: null,
          md5_checksum: quickContentHash(data),
        });

        let idx = 1;
        for (const [rawKey, att] of attEntries) {
          const content =
            att.content instanceof Uint8Array ? att.content : new Uint8Array(att.content || []);
          const { cleanName } = parseFolderPrefix(rawKey, att.filename);
          const uniqueKey = bytesMap.has(rawKey) ? `att:${idx}:${rawKey}` : rawKey;
          bytesMap.set(uniqueKey, content);
          files.push({
            key: uniqueKey,
            name: cleanName,
            folder_id: 0,
            description: att.description || "Attachment",
            mime_type: detectMimeType(cleanName, content),
            creation_date: "",
            mod_date: "",
            order: idx,
            size: content.length,
            compressed_size: null,
            md5_checksum: quickContentHash(content),
          });
          idx++;
        }
      }

      const sortedFolderIds = Array.from(folderIds).sort((a, b) => a - b);
      const folders = sortedFolderIds.map((id) => ({
        id,
        name: id === 0 ? "" : folderNameHints.get(id) || `Folder ${id}`,
        parent_id: id === 0 ? null : 0,
      }));

      // Prefer selecting a PDF file in root folder first if available
      const rootPdf = files.find((f) => f.folder_id === 0 && f.mime_type === "application/pdf");
      const anyPdf = files.find((f) => f.mime_type === "application/pdf");
      const initialDoc = (rootPdf || anyPdf || files[0])?.key || null;

      return new JsPortfolio(
        {
          view_mode: "D",
          initial_document: initialDoc,
          sort_keys: [],
          folders,
          schema: [],
          files,
          metadata: {
            creator: "",
            producer: "",
            creation_date: "",
            mod_date: "",
            document_id: "",
            instance_id: "",
            trailer_id: ["", ""],
          },
        },
        bytesMap
      );
    } finally {
      await pdfDoc.destroy().catch(() => {});
    }
  }

  state_json() {
    return JSON.stringify(this._state);
  }

  file_bytes(key) {
    const bytes = this._bytes.get(key);
    if (!bytes) {
      throw new Error(`File not found: ${key}`);
    }
    return bytes;
  }
}

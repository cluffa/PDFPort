import init, { WasmPortfolio } from "./pkg/pdfport_wasm.js";

let portfolio = null;
let state = null;
let activeFolderId = 0;
let selectedFileKey = null;
let currentFilename = "Portfolio.pdf";

// Keeps rendered preview DOM nodes + Blob URLs alive so switching between PDFs is instant (<1ms)
// and preserves scroll position & zoom. Keyed by `${file.key}\0${file.md5_checksum}`.
const MAX_CACHED_PREVIEWS = 16;
const previewCache = new Map(); // cacheId -> { slot: HTMLElement, blobUrl: string | null, key: string }
let prewarmTimer = null;
let draggedFileKey = null;

const $ = (id) => document.getElementById(id);

function showToast(msg) {
  const el = $("toast");
  el.textContent = msg;
  el.classList.remove("hidden");
  clearTimeout(el._timer);
  el._timer = setTimeout(() => el.classList.add("hidden"), 3200);
}

function formatBytes(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

function escapeHtml(s) {
  return String(s)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function refreshState() {
  state = JSON.parse(portfolio.state_json());
  if (!state.folders.some((f) => f.id === activeFolderId)) {
    activeFolderId = 0;
  }
  if (selectedFileKey && !state.files.some((f) => f.key === selectedFileKey)) {
    selectedFileKey = null;
  }
  document.body.classList.toggle("no-subfolders", state.folders.length <= 1);
  renderFolders();
  renderSettings();
  renderFiles();
  renderPreview();
  renderSchemaAndMeta();
}

function renderFolders() {
  const tree = $("folder-tree");
  tree.innerHTML = "";

  const countInFolder = (fid) => state.files.filter((f) => f.folder_id === fid).length;

  function renderBranch(parentId, depth) {
    const children = state.folders.filter((f) =>
      parentId === null ? f.id === 0 : f.parent_id === parentId
    );
    for (const folder of children) {
      const row = document.createElement("div");
      row.className = `folder-item${folder.id === activeFolderId ? " active" : ""}`;
      row.style.paddingLeft = `${8 + depth * 14}px`;

      const label = folder.id === 0 ? "/ (Root)" : folder.name;
      const count = countInFolder(folder.id);

      row.innerHTML = `
        <span class="folder-label">
          <span>${folder.id === 0 ? "📁" : "📂"}</span>
          <span>${escapeHtml(label)}</span>
          <span class="folder-count">(${count})</span>
        </span>
        ${folder.id !== 0 ? `<button class="folder-del" title="Delete folder">✕</button>` : ""}
      `;

      row.addEventListener("click", (e) => {
        if (e.target.classList.contains("folder-del")) return;
        activeFolderId = folder.id;
        renderFolders();
        renderFiles();
      });

      const delBtn = row.querySelector(".folder-del");
      if (delBtn) {
        delBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          if (confirm(`Delete folder "${folder.name}" and its files?`)) {
            try {
              portfolio.remove_folder(folder.id);
              refreshState();
              showToast(`Deleted folder "${folder.name}"`);
            } catch (err) {
              showToast(`Error: ${err}`);
            }
          }
        });
      }

      tree.appendChild(row);
      renderBranch(folder.id, depth + 1);
    }
  }

  renderBranch(null, 0);

  // Breadcrumb
  const parts = [];
  let cur = activeFolderId;
  while (cur !== 0) {
    const f = state.folders.find((x) => x.id === cur);
    if (!f) break;
    parts.unshift(f.name);
    cur = f.parent_id ?? 0;
  }
  $("folder-breadcrumb").textContent = parts.length ? `/ ${parts.join(" / ")}` : "/ (Root)";
}

function renderSettings() {
  $("view-mode-select").value = state.view_mode;

  const initSel = $("initial-doc-select");
  initSel.innerHTML = `<option value="">(None / Cover Sheet)</option>`;
  for (const f of state.files) {
    const opt = document.createElement("option");
    opt.value = f.key;
    opt.textContent = f.name;
    if (f.key === state.initial_document) opt.selected = true;
    initSel.appendChild(opt);
  }

  const totalSize = state.files.reduce((acc, f) => acc + f.size, 0);
  $("portfolio-stats").innerHTML =
    `Files: ${state.files.length}<br>` +
    `Folders: ${state.folders.length}<br>` +
    `Payload: ${formatBytes(totalSize)}<br>` +
    `Sort: ${state.sort_keys.join(", ")}`;
}

function renderFiles() {
  const query = $("search-input").value.trim().toLowerCase();
  const tbody = $("file-list");
  tbody.innerHTML = "";

  const visible = state.files
    .filter((f) => f.folder_id === activeFolderId)
    .filter((f) => !query || f.name.toLowerCase().includes(query) || f.description.toLowerCase().includes(query))
    .sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));

  $("empty-state").classList.toggle("hidden", visible.length > 0);

  for (const f of visible) {
    const tr = document.createElement("tr");
    if (f.key === selectedFileKey) tr.classList.add("selected");

    const isInit = f.key === state.initial_document;
    tr.innerHTML = `
      <td class="mono">${Number.isInteger(f.order) ? f.order : f.order.toFixed(1)}</td>
      <td class="file-name-cell">
        ${escapeHtml(f.name)}
        ${isInit ? `<span class="badge badge-init">Initial</span>` : ""}
        ${f.description ? `<div class="file-desc-sub">${escapeHtml(f.description)}</div>` : ""}
      </td>
      <td class="advanced-only"><span class="badge">${escapeHtml(f.mime_type)}</span></td>
      <td class="mono">${formatBytes(f.size)}</td>
      <td class="mono advanced-only">${escapeHtml(f.md5_checksum.slice(0, 8))}</td>
      <td class="col-actions">
        <span class="btn-icon act-drag" draggable="true" role="button" tabindex="0" title="Drag to reorder" aria-label="Drag to reorder">⋮⋮</span>
        <button class="btn-icon act-dl" title="Download">↓</button>
        <button class="btn-icon act-del" title="Remove">✕</button>
      </td>
    `;

    tr.dataset.key = f.key;
    const dragHandle = tr.querySelector(".act-drag");
    dragHandle.addEventListener("click", (e) => e.stopPropagation());
    dragHandle.addEventListener("dragstart", (e) => {
      e.stopPropagation();
      draggedFileKey = f.key;
      tr.classList.add("dragging");
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/x-pdfport-row", f.key);
      if (e.dataTransfer.setDragImage) {
        e.dataTransfer.setDragImage(tr, 24, 16);
      }
    });
    dragHandle.addEventListener("dragend", () => {
      tr.classList.remove("dragging");
      draggedFileKey = null;
      tbody.querySelectorAll("tr").forEach((r) => r.classList.remove("drop-above", "drop-below"));
    });

    tr.addEventListener("dragover", (e) => {
      if (!draggedFileKey || draggedFileKey === f.key) return;
      e.preventDefault();
      e.stopPropagation();
      e.dataTransfer.dropEffect = "move";
      const rect = tr.getBoundingClientRect();
      const after = e.clientY > rect.top + rect.height / 2;
      tbody.querySelectorAll("tr").forEach((r) => r.classList.remove("drop-above", "drop-below"));
      tr.classList.add(after ? "drop-below" : "drop-above");
    });

    tr.addEventListener("dragleave", () => {
      tr.classList.remove("drop-above", "drop-below");
    });

    tr.addEventListener("drop", (e) => {
      if (!draggedFileKey || draggedFileKey === f.key) return;
      e.preventDefault();
      e.stopPropagation();
      const rect = tr.getBoundingClientRect();
      const after = e.clientY > rect.top + rect.height / 2;
      const sourceKey = draggedFileKey;
      draggedFileKey = null;
      tbody.querySelectorAll("tr").forEach((r) => r.classList.remove("drop-above", "drop-below", "dragging"));
      reorderVisibleFiles(sourceKey, f.key, after);
    });

    tr.addEventListener("click", (e) => {
      if (e.target.closest("button")) return;
      selectedFileKey = f.key;
      renderFiles();
      renderPreview();
    });

    tr.querySelector(".act-dl").addEventListener("click", () => downloadEmbeddedFile(f));
    tr.querySelector(".act-del").addEventListener("click", () => {
      try {
        portfolio.remove_file(f.key);
        refreshState();
        showToast(`Removed ${f.name}`);
      } catch (err) {
        showToast(`Error: ${err}`);
      }
    });

    tbody.appendChild(tr);
  }
}

function reorderVisibleFiles(sourceKey, targetKey, insertAfter) {
  const folderFiles = state.files
    .filter((f) => f.folder_id === activeFolderId)
    .sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
  const fromIdx = folderFiles.findIndex((f) => f.key === sourceKey);
  if (fromIdx === -1) return;
  const [moved] = folderFiles.splice(fromIdx, 1);
  let toIdx = folderFiles.findIndex((f) => f.key === targetKey);
  if (toIdx === -1) return;
  if (insertAfter) toIdx += 1;
  folderFiles.splice(toIdx, 0, moved);

  try {
    for (let i = 0; i < folderFiles.length; i++) {
      portfolio.update_file_metadata(folderFiles[i].key, undefined, i, undefined);
    }
    refreshState();
    showToast(`Moved "${moved.name}" to position ${toIdx}`);
  } catch (err) {
    showToast(`Reorder failed: ${err}`);
  }
}

function clearPreviewCache() {
  if (prewarmTimer) {
    clearTimeout(prewarmTimer);
    prewarmTimer = null;
  }
  for (const entry of previewCache.values()) {
    entry.slot.remove();
    if (entry.blobUrl) URL.revokeObjectURL(entry.blobUrl);
  }
  previewCache.clear();
}

function prunePreviewCache() {
  if (!state) return;
  const validIds = new Set(state.files.map((f) => `${f.key}\0${f.md5_checksum}`));
  for (const [id, entry] of previewCache.entries()) {
    if (!validIds.has(id)) {
      entry.slot.remove();
      if (entry.blobUrl) URL.revokeObjectURL(entry.blobUrl);
      previewCache.delete(id);
    }
  }
}

function getOrCreatePreviewSlot(file) {
  const cacheId = `${file.key}\0${file.md5_checksum}`;
  const existing = previewCache.get(cacheId);
  if (existing) {
    // Refresh LRU order
    previewCache.delete(cacheId);
    previewCache.set(cacheId, existing);
    return existing;
  }

  // Evict oldest inactive entry if cache is full
  if (previewCache.size >= MAX_CACHED_PREVIEWS) {
    for (const [oldId, oldEntry] of previewCache.entries()) {
      if (!oldEntry.slot.classList.contains("active")) {
        oldEntry.slot.remove();
        if (oldEntry.blobUrl) URL.revokeObjectURL(oldEntry.blobUrl);
        previewCache.delete(oldId);
        break;
      }
    }
  }

  const slot = document.createElement("div");
  slot.className = "preview-slot";
  let blobUrl = null;

  const bytes = portfolio.file_bytes(file.key);
  const blob = new Blob([bytes], { type: file.mime_type || "application/octet-stream" });

  if (file.mime_type === "application/pdf") {
    blobUrl = URL.createObjectURL(blob);
    const iframe = document.createElement("iframe");
    iframe.src = blobUrl;
    iframe.title = file.name;
    slot.appendChild(iframe);
  } else if (file.mime_type.startsWith("image/")) {
    blobUrl = URL.createObjectURL(blob);
    const img = document.createElement("img");
    img.src = blobUrl;
    img.alt = file.name;
    slot.appendChild(img);
  } else if (
    file.mime_type.startsWith("text/") ||
    file.mime_type === "application/json" ||
    file.mime_type === "application/xml"
  ) {
    const pre = document.createElement("pre");
    pre.textContent = new TextDecoder().decode(bytes);
    slot.appendChild(pre);
  } else {
    slot.innerHTML = `<div class="empty-state">Binary attachment (${escapeHtml(file.mime_type)}, ${formatBytes(file.size)})</div>`;
  }

  $("preview-stage").appendChild(slot);
  const entry = { slot, blobUrl, key: file.key };
  previewCache.set(cacheId, entry);
  return entry;
}

function schedulePrewarmAdjacent(currentFile) {
  if (prewarmTimer) clearTimeout(prewarmTimer);
  prewarmTimer = setTimeout(() => {
    if (!state || !portfolio) return;
    const siblings = state.files
      .filter((f) => f.folder_id === currentFile.folder_id)
      .sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
    const idx = siblings.findIndex((f) => f.key === currentFile.key);
    if (idx === -1) return;
    // Pre-warm the next 2 and previous 1 files in the active folder so first-click switching is instant
    const candidates = [siblings[idx + 1], siblings[idx - 1], siblings[idx + 2]].filter(Boolean);
    for (const cand of candidates) {
      const id = `${cand.key}\0${cand.md5_checksum}`;
      if (!previewCache.has(id) && previewCache.size < MAX_CACHED_PREVIEWS) {
        try {
          getOrCreatePreviewSlot(cand);
        } catch {
          // ignore prewarm errors
        }
      }
    }
  }, 180);
}

function renderPreview() {
  prunePreviewCache();
  const file = state.files.find((f) => f.key === selectedFileKey);
  $("preview-empty").classList.toggle("hidden", Boolean(file));
  $("preview-container").classList.toggle("hidden", !file);
  if (!file) {
    for (const entry of previewCache.values()) {
      entry.slot.classList.remove("active");
    }
    return;
  }

  $("preview-title").textContent = file.name;
  $("edit-name").value = file.name;
  $("edit-order").value = file.order;
  $("edit-desc").value = file.description;

  const folderSel = $("edit-folder");
  folderSel.innerHTML = "";
  for (const fld of state.folders) {
    const opt = document.createElement("option");
    opt.value = String(fld.id);
    opt.textContent = fld.id === 0 ? "/ (Root)" : `${fld.name} (ID ${fld.id})`;
    if (fld.id === file.folder_id) opt.selected = true;
    folderSel.appendChild(opt);
  }

  const activeEntry = getOrCreatePreviewSlot(file);
  for (const entry of previewCache.values()) {
    entry.slot.classList.toggle("active", entry === activeEntry);
  }
  schedulePrewarmAdjacent(file);
}

function renderSchemaAndMeta() {
  const schemaEl = $("schema-list");
  schemaEl.innerHTML = "";
  const sortedSchema = [...state.schema].sort((a, b) => a.order - b.order);
  for (const col of sortedSchema) {
    const row = document.createElement("div");
    row.className = "kv-row";
    row.innerHTML = `<span class="k">/${escapeHtml(col.key)} (${escapeHtml(col.subtype)})</span><span class="v">${escapeHtml(col.label)} · O=${col.order}</span>`;
    schemaEl.appendChild(row);
  }

  const m = state.metadata;
  const metaRows = [
    ["Creator", m.creator],
    ["Producer", m.producer],
    ["CreationDate", m.creation_date],
    ["ModDate", m.mod_date],
    ["DocumentID", m.document_id],
    ["InstanceID", m.instance_id],
    ["Trailer /ID[0]", m.trailer_id[0]],
    ["Trailer /ID[1]", m.trailer_id[1]],
  ];
  const metaEl = $("doc-meta-list");
  metaEl.innerHTML = "";
  for (const [k, v] of metaRows) {
    const row = document.createElement("div");
    row.className = "kv-row";
    row.innerHTML = `<span class="k">${escapeHtml(k)}</span><span class="v">${escapeHtml(v)}</span>`;
    metaEl.appendChild(row);
  }
}

function renderRawObjects() {
  try {
    const insp = JSON.parse(portfolio.raw_inspection_json());
    $("objects-summary").textContent =
      `PDF ${insp.pdf_version} · ${formatBytes(insp.file_size)} · ${insp.object_count} objects · ${insp.is_linearized ? "Linearized" : "Standard"}`;
    const tbody = $("objects-list");
    tbody.innerHTML = "";
    for (const o of insp.raw_objects) {
      const tr = document.createElement("tr");
      tr.innerHTML = `
        <td>${o.obj_num}</td>
        <td>${escapeHtml(o.location)}</td>
        <td>${escapeHtml(o.obj_type)}</td>
        <td>${escapeHtml(o.preview)}</td>
      `;
      tbody.appendChild(tr);
    }
  } catch (err) {
    $("objects-summary").textContent = `Inspection error: ${err}`;
  }
}

async function downloadBlob(bytes, filename, mime) {
  if (window.__PDFPORT_DESKTOP_TOKEN__) {
    try {
      const resp = await fetch(`/__save?filename=${encodeURIComponent(filename)}`, {
        method: "POST",
        headers: { "X-PdfPort-Token": window.__PDFPORT_DESKTOP_TOKEN__ },
        body: bytes,
      });
      if (resp.status === 200) {
        const savedPath = await resp.text();
        showToast(`Saved to ${savedPath}`);
      } else if (resp.status !== 204) {
        showToast(`Save failed: ${await resp.text()}`);
      }
      return;
    } catch (err) {
      showToast(`Save failed: ${err}`);
      return;
    }
  }
  const blob = new Blob([bytes], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function downloadEmbeddedFile(file) {
  const bytes = portfolio.file_bytes(file.key);
  downloadBlob(bytes, file.name, file.mime_type || "application/octet-stream");
}

async function openPortfolioBytes(bytes, name) {
  try {
    clearPreviewCache();
    portfolio = WasmPortfolio.from_bytes(new Uint8Array(bytes));
    currentFilename = name || "Portfolio.pdf";
    activeFolderId = 0;
    selectedFileKey = null;
    refreshState();
    if (state.files.length > 0) {
      selectedFileKey = state.initial_document || state.files[0].key;
      renderFiles();
      renderPreview();
    }
    showToast(`Opened ${currentFilename} (${state.files.length} files)`);
  } catch (err) {
    showToast(`Failed to open PDF Portfolio: ${err}`);
  }
}

async function addFilesToCurrentFolder(fileList) {
  const convertImages = $("convert-images-toggle")?.checked ?? true;
  let totalAdded = 0;
  let converted = 0;
  let unpackedPortfolios = 0;
  for (const file of fileList) {
    const buf = await file.arrayBuffer();
    const outcome = JSON.parse(
      portfolio.add_file(
        file.name,
        new Uint8Array(buf),
        activeFolderId,
        "",
        true,
        convertImages,
        true
      )
    );
    totalAdded += outcome.added_names.length;
    converted += outcome.converted_images;
    if (outcome.unpacked_portfolio) {
      unpackedPortfolios++;
    }
  }
  refreshState();
  const details = [];
  if (unpackedPortfolios > 0) {
    details.push(`extracted from ${unpackedPortfolios} portfolio${unpackedPortfolios === 1 ? "" : "s"}`);
  }
  if (converted > 0) {
    details.push(`${converted} image${converted === 1 ? "" : "s"} converted to PDF`);
  }
  const suffix = details.length ? ` (${details.join(", ")})` : "";
  showToast(`Added ${totalAdded} file(s)${suffix}`);
}

async function tryLoadSamplePortfolio() {
  for (const url of ["./sample.pdf", "../fixtures/NestedFoldersUI.pdf"]) {
    try {
      const resp = await fetch(url);
      if (resp.ok) {
        const buf = await resp.arrayBuffer();
        await openPortfolioBytes(buf, "NestedFoldersUI.pdf");
        return true;
      }
    } catch {
      // try next candidate
    }
  }
  return false;
}

function setSimpleView(enabled) {
  document.body.classList.toggle("simple-view", enabled);
  const btn = $("btn-simple-toggle");
  if (btn) {
    btn.textContent = enabled ? "Advanced View" : "Simple View";
    btn.classList.toggle("btn-simple-active", enabled);
  }
  if (enabled) {
    // Ensure Preview tab is visible when switching to Simple View
    document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
    document.querySelectorAll(".tab-content").forEach((c) => c.classList.remove("active"));
    document.querySelector('.tab[data-tab="preview"]')?.classList.add("active");
    $("tab-preview")?.classList.add("active");
  }
  try {
    localStorage.setItem("pdfport_simple_view", enabled ? "1" : "0");
  } catch {
    // ignore storage restrictions
  }
}

function setLayoutMode(mode) {
  const isSide = mode === "side";
  document.body.classList.toggle("layout-side", isSide);
  document.body.classList.toggle("layout-stacked", !isSide);
  const btn = $("btn-layout-toggle");
  if (btn) {
    btn.textContent = isSide ? "Stacked View" : "Side-by-Side";
    btn.classList.toggle("btn-layout-active", isSide);
  }
  try {
    localStorage.setItem("pdfport_layout_mode", isSide ? "side" : "stacked");
  } catch {
    // ignore storage restrictions
  }
}

function wireEvents() {
  $("btn-simple-toggle")?.addEventListener("click", () => {
    setSimpleView(!document.body.classList.contains("simple-view"));
  });

  $("btn-layout-toggle")?.addEventListener("click", () => {
    const currentlySide =
      document.body.classList.contains("layout-side") ||
      (!document.body.classList.contains("layout-stacked") && window.innerWidth > 1050);
    setLayoutMode(currentlySide ? "stacked" : "side");
  });

  $("open-portfolio-input").addEventListener("change", async (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const buf = await file.arrayBuffer();
    await openPortfolioBytes(buf, file.name);
    e.target.value = "";
  });

  $("btn-load-sample").addEventListener("click", async () => {
    const ok = await tryLoadSamplePortfolio();
    if (!ok) {
      showToast("Could not load sample portfolio");
    }
  });

  $("btn-new").addEventListener("click", () => {
    clearPreviewCache();
    portfolio = new WasmPortfolio();
    currentFilename = "NewPortfolio.pdf";
    activeFolderId = 0;
    selectedFileKey = null;
    refreshState();
    showToast("Created empty PDF Portfolio");
  });

  $("btn-export").addEventListener("click", () => {
    try {
      const bytes = portfolio.to_bytes();
      downloadBlob(bytes, currentFilename, "application/pdf");
      showToast(`Exported ${currentFilename} (${formatBytes(bytes.length)})`);
    } catch (err) {
      showToast(`Export failed: ${err}`);
    }
  });

  $("btn-new-folder").addEventListener("click", () => {
    const name = prompt("New subfolder name:");
    if (!name || !name.trim()) return;
    try {
      const newId = portfolio.create_folder(activeFolderId, name.trim());
      activeFolderId = newId;
      refreshState();
      showToast(`Created folder "${name.trim()}"`);
    } catch (err) {
      showToast(`Error: ${err}`);
    }
  });

  $("view-mode-select").addEventListener("change", (e) => {
    portfolio.set_view_mode(e.target.value);
    refreshState();
  });

  $("initial-doc-select").addEventListener("change", (e) => {
    portfolio.set_initial_document(e.target.value || null);
    refreshState();
  });

  $("search-input").addEventListener("input", renderFiles);

  $("add-files-input").addEventListener("change", async (e) => {
    if (e.target.files?.length) {
      await addFilesToCurrentFolder(e.target.files);
      e.target.value = "";
    }
  });

  // Drag & Drop onto files panel (OS files only; ignore internal row reorders)
  const dz = $("dropzone");
  dz.addEventListener("dragover", (e) => {
    if (draggedFileKey) return;
    e.preventDefault();
    dz.classList.add("drag-over");
  });
  dz.addEventListener("dragleave", () => dz.classList.remove("drag-over"));
  dz.addEventListener("drop", async (e) => {
    if (draggedFileKey) return;
    e.preventDefault();
    dz.classList.remove("drag-over");
    if (e.dataTransfer?.files?.length) {
      await addFilesToCurrentFolder(e.dataTransfer.files);
    }
  });

  $("btn-download-file").addEventListener("click", () => {
    const f = state.files.find((x) => x.key === selectedFileKey);
    if (f) downloadEmbeddedFile(f);
  });

  $("btn-save-meta").addEventListener("click", () => {
    const f = state.files.find((x) => x.key === selectedFileKey);
    if (!f) return;
    try {
      const newName = $("edit-name").value.trim();
      const newOrder = parseFloat($("edit-order").value);
      const newDesc = $("edit-desc").value;
      const newFolder = parseInt($("edit-folder").value, 10);

      let curKey = f.key;
      if (newName && newName !== f.name) {
        portfolio.rename_file(curKey, newName);
        curKey = f.folder_id > 0 ? `<${f.folder_id}>${newName}` : newName;
      }
      portfolio.update_file_metadata(
        curKey,
        newDesc,
        Number.isFinite(newOrder) ? newOrder : undefined,
        newFolder
      );
      selectedFileKey = newFolder > 0 ? `<${newFolder}>${newName || f.name}` : (newName || f.name);
      activeFolderId = newFolder;
      refreshState();
      showToast("Updated file metadata");
    } catch (err) {
      showToast(`Update failed: ${err}`);
    }
  });

  $("btn-remove-selected").addEventListener("click", () => {
    if (!selectedFileKey) return;
    try {
      portfolio.remove_file(selectedFileKey);
      selectedFileKey = null;
      refreshState();
      showToast("Removed file");
    } catch (err) {
      showToast(`Error: ${err}`);
    }
  });

  // Tabs
  for (const btn of document.querySelectorAll(".tab")) {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".tab-content").forEach((c) => c.classList.remove("active"));
      btn.classList.add("active");
      $(`tab-${btn.dataset.tab}`).classList.add("active");
      if (btn.dataset.tab === "objects") {
        renderRawObjects();
      }
    });
  }

  $("btn-refresh-objects").addEventListener("click", renderRawObjects);
}

async function main() {
  await init();
  portfolio = new WasmPortfolio();
  wireEvents();
  try {
    if (localStorage.getItem("pdfport_simple_view") === "1") {
      setSimpleView(true);
    }
    const savedLayout = localStorage.getItem("pdfport_layout_mode");
    if (savedLayout === "side" || savedLayout === "stacked") {
      setLayoutMode(savedLayout);
    } else {
      setLayoutMode(window.innerWidth > 850 ? "side" : "stacked");
    }
  } catch {
    setLayoutMode(window.innerWidth > 850 ? "side" : "stacked");
  }
  if (await tryLoadSamplePortfolio()) {
    return;
  }
  refreshState();
}

main();

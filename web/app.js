import * as pdfjsLib from "./vendor/pdf.min.js";
import { JsPortfolio } from "./js-portfolio.js";

pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
  "./vendor/pdf.worker.min.js",
  import.meta.url
).href;

let WasmPortfolioCtor = null;
let wasmAvailable = false;
let wasmInitSettled = false;
let wasmInitPromise = null;

let nextTabSeq = 1;
const openTabs = [];
let activeTabId = null;

let portfolio = null;
let state = null;
let activeFolderId = 0;
let selectedFileKey = null;
let currentFilename = "New Tab";
let viewerMode = true;
let hasLoadedDocument = false;
let viewerDrawerOpen = false;
let currentSourceUrl = null;
const isExtensionContext =
  window.location.protocol === "chrome-extension:" ||
  window.location.protocol === "moz-extension:";

// Keeps rendered canvas preview slots alive across tab & file switches so switching is instant (<1ms)
// and preserves scroll position & zoom. Keyed by `${tabId}\0${file.key}\0${file.md5_checksum}`.
const MAX_CACHED_PREVIEWS = 24;
const MIN_ZOOM_SCALE = 0.1;
const MAX_ZOOM_SCALE = 12.0;
const previewCache = new Map();
let fileWarnings = new Map(); // file.key -> string[] of detected Word layout limitations
let dismissedWarnings = new Set(); // file.key
let activePreviewEntry = null;
let prewarmTimer = null;
let resizeRefitTimer = null;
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

function previewCacheKey(file, tabId = activeTabId) {
  return `${tabId || "t0"}\0${file.key}\0${file.md5_checksum}`;
}

function createTabRecord(overrides = {}) {
  return {
    id: `tab_${nextTabSeq++}`,
    portfolio: wasmAvailable && WasmPortfolioCtor ? new WasmPortfolioCtor() : JsPortfolio.empty(),
    state: null,
    activeFolderId: 0,
    selectedFileKey: null,
    currentFilename: "New Tab",
    currentSourceUrl: null,
    hasLoadedDocument: false,
    viewerDrawerOpen: false,
    fileWarnings: new Map(),
    dismissedWarnings: new Set(),
    ...overrides,
  };
}

function getActiveTab() {
  return openTabs.find((t) => t.id === activeTabId) || null;
}

function saveActiveTabState() {
  const tab = getActiveTab();
  if (!tab) return;
  if (activePreviewEntry && activePreviewEntry.scroller) {
    activePreviewEntry.scrollTop = activePreviewEntry.scroller.scrollTop;
    activePreviewEntry.scrollLeft = activePreviewEntry.scroller.scrollLeft;
  }
  tab.portfolio = portfolio;
  tab.state = state;
  tab.activeFolderId = activeFolderId;
  tab.selectedFileKey = selectedFileKey;
  tab.currentFilename = currentFilename;
  tab.currentSourceUrl = currentSourceUrl;
  tab.hasLoadedDocument = hasLoadedDocument;
  tab.viewerDrawerOpen = viewerDrawerOpen;
  tab.fileWarnings = fileWarnings;
  tab.dismissedWarnings = dismissedWarnings;
}

function loadTabStateIntoGlobals(tab) {
  activeTabId = tab.id;
  portfolio = tab.portfolio;
  state = tab.state;
  activeFolderId = tab.activeFolderId;
  selectedFileKey = tab.selectedFileKey;
  currentFilename = tab.currentFilename;
  currentSourceUrl = tab.currentSourceUrl;
  hasLoadedDocument = tab.hasLoadedDocument;
  viewerDrawerOpen = tab.viewerDrawerOpen;
  fileWarnings = tab.fileWarnings;
  dismissedWarnings = tab.dismissedWarnings;
}

function activateTab(tabId) {
  if (tabId === activeTabId) return;
  const target = openTabs.find((t) => t.id === tabId);
  if (!target) return;
  saveActiveTabState();
  loadTabStateIntoGlobals(target);
  document.body.classList.remove("is-loading-doc");
  showViewerUrlError("");
  const urlInput = $("viewer-url-input");
  if (urlInput) urlInput.value = currentSourceUrl || "";
  refreshState();
  setViewerDrawerOpen(viewerDrawerOpen);
  scheduleActivePdfRefit(30);
}

function openNewBlankTab() {
  saveActiveTabState();
  const tab = createTabRecord();
  openTabs.push(tab);
  loadTabStateIntoGlobals(tab);
  document.body.classList.remove("is-loading-doc");
  showViewerUrlError("");
  const urlInput = $("viewer-url-input");
  if (urlInput) urlInput.value = "";
  refreshState();
  setViewerDrawerOpen(false);
  renderDocTabs();
  if (viewerMode) {
    $("viewer-url-input")?.focus();
  }
  return tab;
}

function ensureTargetTabForOpen() {
  saveActiveTabState();
  const cur = getActiveTab();
  if (cur && !cur.hasLoadedDocument && (!cur.state || cur.state.files.length === 0)) {
    return cur;
  }
  const tab = createTabRecord();
  openTabs.push(tab);
  loadTabStateIntoGlobals(tab);
  return tab;
}

function closeTab(tabId) {
  const idx = openTabs.findIndex((t) => t.id === tabId);
  if (idx === -1) return;
  disposeTabPreviews(tabId);
  openTabs.splice(idx, 1);

  if (openTabs.length === 0) {
    const fresh = createTabRecord();
    openTabs.push(fresh);
    loadTabStateIntoGlobals(fresh);
    document.body.classList.remove("is-loading-doc");
    showViewerUrlError("");
    const urlInput = $("viewer-url-input");
    if (urlInput) urlInput.value = "";
    refreshState();
    setViewerDrawerOpen(false);
    return;
  }

  if (tabId === activeTabId) {
    const nextTab = openTabs[Math.min(idx, openTabs.length - 1)];
    loadTabStateIntoGlobals(nextTab);
    document.body.classList.remove("is-loading-doc");
    showViewerUrlError("");
    const urlInput = $("viewer-url-input");
    if (urlInput) urlInput.value = currentSourceUrl || "";
    refreshState();
    setViewerDrawerOpen(viewerDrawerOpen);
    scheduleActivePdfRefit(30);
  } else {
    renderDocTabs();
  }
}

function renderDocTabs() {
  const bar = $("doc-tabbar");
  const list = $("doc-tabs-list");
  if (!bar || !list) return;

  saveActiveTabState();
  const showBar = openTabs.length > 1 || openTabs.some((t) => t.hasLoadedDocument);
  bar.classList.toggle("hidden", !showBar);
  document.body.classList.toggle("has-tabbar", showBar);
  if (!showBar) return;

  list.innerHTML = "";
  for (const tab of openTabs) {
    const isActive = tab.id === activeTabId;
    const fileCount = tab.state?.files?.length || 0;
    const title = tab.hasLoadedDocument ? tab.currentFilename : "New Tab";

    const tabEl = document.createElement("div");
    tabEl.className = `doc-tab${isActive ? " active" : ""}`;
    tabEl.setAttribute("role", "tab");
    tabEl.setAttribute("aria-selected", String(isActive));
    tabEl.tabIndex = isActive ? 0 : -1;
    tabEl.title = title;

    const titleSpan = document.createElement("span");
    titleSpan.className = "doc-tab-title";
    titleSpan.textContent = title;
    tabEl.appendChild(titleSpan);

    if (tab.hasLoadedDocument && fileCount > 1) {
      const countSpan = document.createElement("span");
      countSpan.className = "doc-tab-count";
      countSpan.textContent = String(fileCount);
      tabEl.appendChild(countSpan);
    }

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "doc-tab-close";
    closeBtn.title = `Close ${title}`;
    closeBtn.setAttribute("aria-label", `Close ${title}`);
    closeBtn.textContent = "×";
    closeBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      closeTab(tab.id);
    });
    tabEl.appendChild(closeBtn);

    tabEl.addEventListener("click", () => activateTab(tab.id));
    tabEl.addEventListener("auxclick", (e) => {
      if (e.button === 1) {
        e.preventDefault();
        closeTab(tab.id);
      }
    });
    tabEl.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        activateTab(tab.id);
      }
    });

    list.appendChild(tabEl);
    if (isActive) {
      tabEl.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    }
  }
}

function refreshState() {
  state = JSON.parse(portfolio.state_json());
  if (!state.folders.some((f) => f.id === activeFolderId)) {
    activeFolderId = 0;
  }
  if (selectedFileKey && !state.files.some((f) => f.key === selectedFileKey)) {
    selectedFileKey = null;
  }
  if (state.files.length > 0) {
    hasLoadedDocument = true;
  }
  document.body.classList.toggle("no-subfolders", state.folders.length <= 1);
  saveActiveTabState();
  renderDocTabs();
  updateViewerChrome();
  renderFolders();
  renderSettings();
  renderFiles();
  renderViewerDrawer();
  renderPreview();
  renderSchemaAndMeta();
}

function isMultiFilePortfolio() {
  return Boolean(state && (state.files.length > 1 || state.folders.length > 1));
}

function setViewerDrawerOpen(open) {
  viewerDrawerOpen = Boolean(open && isMultiFilePortfolio());
  document.body.classList.toggle("viewer-drawer-open", viewerDrawerOpen);
  const btn = $("btn-viewer-files");
  if (btn) {
    btn.setAttribute("aria-expanded", String(viewerDrawerOpen));
  }
  scheduleActivePdfRefit(40);
}

function appendBypassHash(url) {
  if (!url) return "#";
  try {
    const parsed = new URL(url);
    parsed.hash = "pdfport-bypass=1";
    return parsed.href;
  } catch {
    return url;
  }
}

function updateViewerChrome() {
  const hasDoc = Boolean(hasLoadedDocument && state && state.files.length > 0);
  document.body.classList.toggle("is-empty", !hasDoc);

  const titleEl = $("viewer-doc-title");
  if (titleEl) {
    titleEl.textContent = hasDoc ? currentFilename : "PdfPort";
    titleEl.title = hasDoc ? currentFilename : "PdfPort";
  }

  document.title = hasDoc
    ? `${currentFilename} — PdfPort`
    : viewerMode
      ? "PdfPort — Minimalist PDF & Portfolio Viewer"
      : "PdfPort — Adobe PDF Portfolio Editor";

  const multi = hasDoc && isMultiFilePortfolio();
  const filesBtn = $("btn-viewer-files");
  const filesLabel = $("viewer-files-label");
  const badgeEl = $("viewer-doc-badge");
  if (filesBtn) {
    filesBtn.classList.toggle("hidden", !multi);
    filesBtn.setAttribute("aria-expanded", String(viewerDrawerOpen && multi));
  }
  if (filesLabel && state) {
    filesLabel.textContent = `Files (${state.files.length})`;
  }
  if (badgeEl) {
    badgeEl.classList.toggle("hidden", !multi);
    if (multi) {
      badgeEl.textContent = `${state.files.length} files`;
    }
  }
  if (!multi && viewerDrawerOpen) {
    viewerDrawerOpen = false;
    document.body.classList.remove("viewer-drawer-open");
  }

  const origBtn = $("btn-open-original");
  if (origBtn) {
    if (hasDoc && currentSourceUrl) {
      origBtn.href = appendBypassHash(currentSourceUrl);
      origBtn.classList.remove("hidden");
    } else {
      origBtn.classList.add("hidden");
    }
  }
}

function renderViewerDrawer() {
  const folderList = $("viewer-folder-list");
  const fileList = $("viewer-file-list");
  if (!folderList || !fileList || !state) return;

  const hasSubfolders = state.folders.length > 1;
  folderList.classList.toggle("hidden", !hasSubfolders);
  folderList.innerHTML = "";
  if (hasSubfolders) {
    for (const folder of state.folders) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `viewer-folder-pill${folder.id === activeFolderId ? " active" : ""}`;
      btn.textContent = folder.id === 0 ? "Root" : folder.name;
      btn.addEventListener("click", () => {
        activeFolderId = folder.id;
        renderFolders();
        renderFiles();
        renderViewerDrawer();
      });
      folderList.appendChild(btn);
    }
  }

  fileList.innerHTML = "";
  const visible = state.files
    .filter((f) => f.folder_id === activeFolderId)
    .sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));

  for (const f of visible) {
    const item = document.createElement("button");
    item.type = "button";
    item.className = `viewer-file-item${f.key === selectedFileKey ? " active" : ""}`;
    item.title = f.name;
    item.innerHTML = `
      <span class="viewer-file-info">
        <span class="viewer-file-name">${escapeHtml(f.name)}</span>
        <span class="viewer-file-size">${formatBytes(f.size)}</span>
      </span>
    `;
    item.addEventListener("click", () => {
      selectedFileKey = f.key;
      renderFiles();
      renderViewerDrawer();
      renderPreview();
      if (window.innerWidth <= 720) {
        setViewerDrawerOpen(false);
      }
    });
    fileList.appendChild(item);
  }
}

function activateJsOnlyMode() {
  wasmAvailable = false;
  document.body.classList.add("js-only-mode");
  $("js-only-badge")?.classList.remove("hidden");
  $("js-only-settings-section")?.classList.remove("hidden");
  if (!viewerMode) {
    setViewerMode(true);
  }
}

async function initWasmEngine(forceJsOnly = false) {
  if (forceJsOnly || typeof WebAssembly === "undefined") {
    wasmInitSettled = true;
    activateJsOnlyMode();
    return false;
  }
  try {
    const mod = await import("./pkg/pdfport_wasm.js");
    await mod.default();
    if (typeof mod.WasmPortfolio !== "function") {
      throw new Error("WasmPortfolio export missing");
    }
    WasmPortfolioCtor = mod.WasmPortfolio;
    wasmAvailable = true;
    wasmInitSettled = true;
    document.body.classList.remove("js-only-mode");
    $("js-only-badge")?.classList.add("hidden");
    $("js-only-settings-section")?.classList.add("hidden");
    for (const t of openTabs) {
      if (!t.hasLoadedDocument && (!t.portfolio || t.portfolio.isReadOnly)) {
        t.portfolio = new WasmPortfolioCtor();
      }
    }
    if (!hasLoadedDocument && (!portfolio || portfolio.isReadOnly)) {
      portfolio = getActiveTab()?.portfolio || new WasmPortfolioCtor();
      refreshState();
    }
    return true;
  } catch {
    wasmInitSettled = true;
    activateJsOnlyMode();
    return false;
  }
}

async function waitForWasmCheck(timeoutMs = 3000) {
  if (wasmInitSettled || !wasmInitPromise) return wasmAvailable;
  let timer;
  try {
    const result = await Promise.race([
      wasmInitPromise,
      new Promise((resolve) => {
        timer = setTimeout(() => resolve(false), timeoutMs);
      }),
    ]);
    if (!wasmInitSettled && result === false) {
      activateJsOnlyMode();
    }
    return Boolean(result);
  } finally {
    clearTimeout(timer);
  }
}

function setViewerMode(enabled) {
  if (!enabled && !wasmAvailable) {
    showToast("Pure-JS Viewer Mode is read-only (WebAssembly unavailable)");
    return;
  }
  viewerMode = Boolean(enabled);
  document.body.classList.toggle("viewer-mode", viewerMode);
  if (viewerMode) {
    document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
    document.querySelectorAll(".tab-content").forEach((c) => c.classList.remove("active"));
    document.querySelector('.tab[data-tab="preview"]')?.classList.add("active");
    $("tab-preview")?.classList.add("active");
    if (!selectedFileKey && state && state.files.length > 0) {
      selectedFileKey = state.initial_document || state.files[0].key;
      renderFiles();
      renderViewerDrawer();
      renderPreview();
    }
  } else {
    document.body.classList.remove("is-loading-doc");
    applySavedSplitSizes();
  }
  updateViewerChrome();
  scheduleActivePdfRefit(40);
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
    const rowWarns = getWarningsForFile(f);
    const warnTitle = rowWarns.length
      ? `Complex Word layout (${rowWarns.join(", ")}): export to PDF from Word first for exact formatting`
      : "";
    tr.innerHTML = `
      <td class="mono">${Number.isInteger(f.order) ? f.order : f.order.toFixed(1)}</td>
      <td class="file-name-cell">
        ${escapeHtml(f.name)}
        ${isInit ? `<span class="badge badge-init">Initial</span>` : ""}
        ${rowWarns.length ? `<span class="badge badge-warn" title="${escapeHtml(warnTitle)}">⚠ Complex Word</span>` : ""}
        ${f.description ? `<div class="file-desc-sub">${escapeHtml(f.description)}</div>` : ""}
      </td>
      <td class="advanced-only col-type"><span class="badge">${escapeHtml(f.mime_type)}</span></td>
      <td class="mono">${formatBytes(f.size)}</td>
      <td class="mono advanced-only col-md5">${escapeHtml(f.md5_checksum.slice(0, 8))}</td>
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

function cancelEntryRenderTasks(entry) {
  if (!entry) return;
  if (entry.pageObserver) {
    entry.pageObserver.disconnect();
    entry.pageObserver = null;
  }
  if (entry.activeRenderTasks) {
    for (const task of entry.activeRenderTasks) {
      try {
        task.cancel();
      } catch {}
    }
    entry.activeRenderTasks.clear();
  }
}

function disposePreviewEntry(entry) {
  if (!entry) return;
  entry.renderVersion = (entry.renderVersion || 0) + 1;
  cancelEntryRenderTasks(entry);
  if (entry.thumbObserver) {
    entry.thumbObserver.disconnect();
    entry.thumbObserver = null;
  }
  if (entry.zoomDebounceTimer) {
    clearTimeout(entry.zoomDebounceTimer);
    entry.zoomDebounceTimer = null;
  }
  entry.slot.remove();
  if (entry.blobUrl) URL.revokeObjectURL(entry.blobUrl);
  if (entry.pdfDoc) {
    entry.pdfDoc.destroy().catch(() => {});
    entry.pdfDoc = null;
  }
}

function disposeTabPreviews(tabId) {
  if (!tabId) return;
  if (prewarmTimer && tabId === activeTabId) {
    clearTimeout(prewarmTimer);
    prewarmTimer = null;
  }
  const prefix = `${tabId}\0`;
  for (const [id, entry] of previewCache.entries()) {
    if (id.startsWith(prefix)) {
      if (activePreviewEntry === entry) activePreviewEntry = null;
      disposePreviewEntry(entry);
      previewCache.delete(id);
    }
  }
}

function clearPreviewCache() {
  if (activeTabId) {
    disposeTabPreviews(activeTabId);
  }
  fileWarnings.clear();
  dismissedWarnings.clear();
}

function prunePreviewCache() {
  if (!state || !activeTabId) return;
  const prefix = `${activeTabId}\0`;
  const validIds = new Set(state.files.map((f) => previewCacheKey(f, activeTabId)));
  for (const [id, entry] of previewCache.entries()) {
    if (id.startsWith(prefix) && !validIds.has(id)) {
      if (activePreviewEntry === entry) activePreviewEntry = null;
      disposePreviewEntry(entry);
      previewCache.delete(id);
    }
  }
}

function getStageWidth(entry) {
  const scrollerW = entry?.scroller?.clientWidth || 0;
  if (scrollerW > 80) {
    return Math.max(180, scrollerW - 32);
  }
  const stage = $("preview-stage");
  const sidebarOffset = entry?.sidebarOpen ? 175 : 0;
  return Math.max(180, (stage?.clientWidth || 420) - sidebarOffset - 32);
}

function updatePdfToolbar(entry) {
  const controls = $("pdf-controls");
  if (!controls) return;
  const isPdf = entry && entry.type === "pdf";
  controls.classList.toggle("hidden", !isPdf);
  if (!isPdf) return;

  const numPages = entry.numPages || 1;
  const curPage = entry.currentPage || 1;
  $("pdf-page-info").textContent = `${curPage} / ${numPages}`;
  $("btn-zoom-fit").textContent =
    entry.zoomMode === "fit" ? "Fit" : `${Math.round((entry.scale || 1) * 100)}%`;

  const sbBtn = $("btn-pdf-sidebar");
  if (sbBtn) {
    sbBtn.classList.toggle("active", Boolean(entry.sidebarOpen));
  }
  syncActiveThumb(entry);
}

function syncActiveThumb(entry) {
  if (!entry || !entry.thumbsPane) return;
  const cur = entry.currentPage || 1;
  entry.thumbsPane.querySelectorAll(".pdf-thumb-item").forEach((el) => {
    el.classList.toggle("active", Number(el.dataset.page) === cur);
  });
}

function scrollToPdfPage(entry, pageNum) {
  const wraps = entry.pagesWrap?.querySelectorAll(".pdf-page-wrap");
  const target = wraps?.[pageNum - 1];
  if (target && entry.scroller) {
    entry.scroller.scrollTo({
      top: Math.max(0, target.offsetTop - 12),
      behavior: "smooth",
    });
  }
}

async function renderPdfThumbnails(entry) {
  if (!entry.pdfDoc || !entry.thumbsPane || entry.thumbsRendered || entry.thumbsRendering) return;
  entry.thumbsRendering = true;
  const pdfDoc = entry.pdfDoc;
  const numPages = pdfDoc.numPages;

  const firstPage = await pdfDoc.getPage(1);
  if (!entry.pdfDoc) {
    entry.thumbsRendering = false;
    return;
  }
  const firstVp = firstPage.getViewport({ scale: 1 });
  const thumbMaxW = 126;
  const estScale = Math.min(0.45, thumbMaxW / firstVp.width);
  const estW = Math.max(1, Math.floor(firstVp.width * estScale));
  const estH = Math.max(1, Math.floor(firstVp.height * estScale));
  const dpr = Math.min(window.devicePixelRatio || 1, 2);

  entry.thumbsPane.innerHTML = "";
  const frag = document.createDocumentFragment();
  const thumbSlots = new Map();

  for (let p = 1; p <= numPages; p++) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `pdf-thumb-item${p === (entry.currentPage || 1) ? " active" : ""}`;
    btn.dataset.page = String(p);
    btn.title = `Go to page ${p}`;
    const canvas = document.createElement("canvas");
    canvas.style.width = `${estW}px`;
    canvas.style.height = `${estH}px`;
    const label = document.createElement("span");
    label.className = "pdf-thumb-label";
    label.textContent = String(p);
    btn.appendChild(canvas);
    btn.appendChild(label);
    btn.addEventListener("click", () => scrollToPdfPage(entry, p));
    frag.appendChild(btn);
    thumbSlots.set(btn, { pageNum: p, canvas, rendered: false, rendering: false });
  }
  entry.thumbsPane.appendChild(frag);

  const drawThumb = async (slot) => {
    if (slot.rendered || slot.rendering || !entry.pdfDoc) return;
    slot.rendering = true;
    try {
      const page = slot.pageNum === 1 ? firstPage : await pdfDoc.getPage(slot.pageNum);
      if (!entry.pdfDoc) return;
      const baseVp = page.getViewport({ scale: 1 });
      const scale = Math.min(0.45, thumbMaxW / baseVp.width);
      const vp = page.getViewport({ scale });
      const cssW = Math.max(1, Math.floor(vp.width));
      const cssH = Math.max(1, Math.floor(vp.height));
      slot.canvas.width = Math.max(1, Math.floor(vp.width * dpr));
      slot.canvas.height = Math.max(1, Math.floor(vp.height * dpr));
      slot.canvas.style.width = `${cssW}px`;
      slot.canvas.style.height = `${cssH}px`;
      const ctx = slot.canvas.getContext("2d", { alpha: false });
      await page.render({
        canvasContext: ctx,
        viewport: vp,
        transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
      }).promise;
      slot.rendered = true;
    } catch {
      // ignore cancelled thumbnail renders
    } finally {
      slot.rendering = false;
    }
  };

  if (entry.thumbObserver) entry.thumbObserver.disconnect();
  const observer = new IntersectionObserver(
    (entries) => {
      for (const io of entries) {
        if (!io.isIntersecting) continue;
        const slot = thumbSlots.get(io.target);
        if (slot) {
          observer.unobserve(io.target);
          drawThumb(slot);
        }
      }
    },
    { root: entry.thumbsPane, rootMargin: "220px 0px" }
  );
  entry.thumbObserver = observer;

  // Render first 4 thumbnails immediately; lazily render the rest as the user scrolls
  let idx = 0;
  for (const [btn, slot] of thumbSlots.entries()) {
    if (idx < 4) {
      drawThumb(slot);
    } else {
      observer.observe(btn);
    }
    idx++;
  }

  entry.thumbsRendered = true;
  entry.thumbsRendering = false;
}

function countOutlineItems(items) {
  if (!Array.isArray(items)) return 0;
  let total = 0;
  for (const it of items) {
    total += 1 + countOutlineItems(it.items);
  }
  return total;
}

async function navigateToBookmark(entry, item) {
  if (!entry.pdfDoc || !item) return;
  try {
    let dest = item.dest;
    if (typeof dest === "string") {
      dest = await entry.pdfDoc.getDestination(dest);
    }
    if (!Array.isArray(dest) || !dest[0]) return;
    const pageIndex =
      typeof dest[0] === "number"
        ? dest[0]
        : await entry.pdfDoc.getPageIndex(dest[0]);
    scrollToPdfPage(entry, pageIndex + 1);
  } catch {
    // ignore unresolved bookmark destinations
  }
}

function renderPdfBookmarks(entry, outline) {
  if (!entry.bookmarksPane) return;
  entry.bookmarksPane.innerHTML = "";
  const count = countOutlineItems(outline);
  entry.bookmarkCount = count;
  if (entry.bookmarksTabBtn) {
    entry.bookmarksTabBtn.textContent = count > 0 ? `Bookmarks (${count})` : "Bookmarks";
  }

  if (count === 0) {
    entry.bookmarksPane.innerHTML = `<div class="pdf-bookmarks-empty">No bookmarks in this PDF.</div>`;
    return;
  }

  function appendItems(items, depth) {
    for (const item of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pdf-bookmark-item";
      btn.style.paddingLeft = `${6 + depth * 12}px`;
      btn.textContent = item.title || "(Untitled)";
      btn.title = item.title || "";
      btn.addEventListener("click", () => navigateToBookmark(entry, item));
      entry.bookmarksPane.appendChild(btn);
      if (Array.isArray(item.items) && item.items.length > 0) {
        appendItems(item.items, depth + 1);
      }
    }
  }

  appendItems(outline, 0);
}

function updateVisiblePdfPage(entry) {
  if (!entry || entry.type !== "pdf" || !entry.scroller || !entry.pagesWrap) return;
  const wraps = entry.pagesWrap.querySelectorAll(".pdf-page-wrap");
  if (!wraps.length) return;
  const viewMid = entry.scroller.scrollTop + entry.scroller.clientHeight * 0.35;
  let current = 1;
  for (let i = 0; i < wraps.length; i++) {
    if (wraps[i].offsetTop <= viewMid) {
      current = i + 1;
    } else {
      break;
    }
  }
  if (current !== entry.currentPage) {
    entry.currentPage = current;
    if (activePreviewEntry === entry) {
      updatePdfToolbar(entry);
    }
  }
}

function attachPdfInteractions(entry) {
  const scroller = entry.scroller;
  let panState = null;
  let scrollRafPending = false;

  scroller.addEventListener(
    "scroll",
    () => {
      entry.scrollTop = scroller.scrollTop;
      entry.scrollLeft = scroller.scrollLeft;
      if (!scrollRafPending) {
        scrollRafPending = true;
        requestAnimationFrame(() => {
          scrollRafPending = false;
          updateVisiblePdfPage(entry);
        });
      }
    },
    { passive: true }
  );

  scroller.addEventListener("pointerdown", (e) => {
    // Allow native text selection inside PDF pages on normal left-click.
    // Pan with middle-click anywhere, or left-click on the empty stage margin outside a page.
    const isMiddle = e.button === 1;
    const isMarginLeft = e.button === 0 && !e.target.closest?.(".pdf-page-wrap");
    if (!isMiddle && !isMarginLeft) return;
    // Ignore clicks on native scrollbars
    if (e.target === scroller && (e.offsetX > scroller.clientWidth || e.offsetY > scroller.clientHeight)) {
      return;
    }
    panState = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      startLeft: scroller.scrollLeft,
      startTop: scroller.scrollTop,
    };
    scroller.classList.add("panning");
    try {
      scroller.setPointerCapture(e.pointerId);
    } catch {}
    e.preventDefault();
  });

  scroller.addEventListener("pointermove", (e) => {
    if (!panState || e.pointerId !== panState.pointerId) return;
    scroller.scrollLeft = panState.startLeft - (e.clientX - panState.startX);
    scroller.scrollTop = panState.startTop - (e.clientY - panState.startY);
  });

  const endPan = (e) => {
    if (!panState || e.pointerId !== panState.pointerId) return;
    panState = null;
    scroller.classList.remove("panning");
  };
  scroller.addEventListener("pointerup", endPan);
  scroller.addEventListener("pointercancel", endPan);

  // Ctrl/Cmd + scroll wheel (and trackpad pinch) zooms the PDF canvas smoothly with coalescing
  scroller.addEventListener(
    "wheel",
    (e) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      const factor = e.deltaY < 0 ? 1.12 : 1 / 1.12;
      const baseScale = entry.scale || 1;
      const nextScale = Math.min(MAX_ZOOM_SCALE, Math.max(MIN_ZOOM_SCALE, baseScale * factor));
      entry.zoomMode = "custom";
      entry.scale = nextScale;
      if (activePreviewEntry === entry) {
        updatePdfToolbar(entry);
      }
      if (entry.zoomDebounceTimer) clearTimeout(entry.zoomDebounceTimer);
      entry.zoomDebounceTimer = setTimeout(() => {
        entry.zoomDebounceTimer = null;
        renderPdfPages(entry);
      }, 45);
    },
    { passive: false }
  );
}

async function renderPdfPages(entry) {
  if (!entry.pdfDoc) return;
  const version = ++entry.renderVersion;
  cancelEntryRenderTasks(entry);

  const pdfDoc = entry.pdfDoc;
  const numPages = pdfDoc.numPages;
  entry.numPages = numPages;

  // Preserve vertical scroll progress across zooms/refits
  const prevScrollRatio =
    entry.scroller && entry.scroller.scrollHeight > entry.scroller.clientHeight
      ? entry.scroller.scrollTop / entry.scroller.scrollHeight
      : 0;

  const firstPage = await pdfDoc.getPage(1);
  if (version !== entry.renderVersion) return;

  const baseVp = firstPage.getViewport({ scale: 1 });
  const availWidth = getStageWidth(entry);
  const scale =
    entry.zoomMode === "fit"
      ? Math.max(MIN_ZOOM_SCALE, Math.min(2.5, availWidth / baseVp.width))
      : Math.max(MIN_ZOOM_SCALE, Math.min(MAX_ZOOM_SCALE, entry.scale || 1));

  entry.scale = scale;
  entry.renderedWidth = availWidth;
  if (activePreviewEntry === entry) {
    updatePdfToolbar(entry);
  }

  const baseDpr = Math.min(window.devicePixelRatio || 1, 2);
  const MAX_CANVAS_DIM = 8192;
  const MAX_CANVAS_PIXELS = 16_777_216; // 4096 x 4096 (matches PDF.js safe GPU limit)
  const estVp = firstPage.getViewport({ scale });
  const estW = Math.max(1, Math.floor(estVp.width));
  const estH = Math.max(1, Math.floor(estVp.height));

  const frag = document.createDocumentFragment();
  const pageSlots = new Map();

  for (let p = 1; p <= numPages; p++) {
    const wrap = document.createElement("div");
    wrap.className = "pdf-page-wrap";
    wrap.style.width = `${estW}px`;
    wrap.style.height = `${estH}px`;
    wrap.style.setProperty("--scale-factor", String(scale));
    const canvas = document.createElement("canvas");
    canvas.style.width = `${estW}px`;
    canvas.style.height = `${estH}px`;
    const textLayerDiv = document.createElement("div");
    textLayerDiv.className = "textLayer";
    wrap.appendChild(canvas);
    wrap.appendChild(textLayerDiv);
    frag.appendChild(wrap);
    pageSlots.set(wrap, { pageNum: p, wrap, canvas, textLayerDiv, rendered: false, rendering: false });
  }

  entry.pagesWrap.innerHTML = "";
  entry.pagesWrap.appendChild(frag);

  if (prevScrollRatio > 0 && entry.scroller) {
    entry.scroller.scrollTop = Math.round(prevScrollRatio * entry.scroller.scrollHeight);
  }

  if (!entry.activeRenderTasks) entry.activeRenderTasks = new Set();

  const drawPage = async (ps) => {
    if (ps.rendered || ps.rendering || version !== entry.renderVersion || !entry.pdfDoc) return;
    ps.rendering = true;
    try {
      const page = ps.pageNum === 1 ? firstPage : await pdfDoc.getPage(ps.pageNum);
      if (version !== entry.renderVersion || !entry.pdfDoc) return;

      const viewport = page.getViewport({ scale });
      const cssW = Math.max(1, Math.floor(viewport.width));
      const cssH = Math.max(1, Math.floor(viewport.height));
      ps.wrap.style.width = `${cssW}px`;
      ps.wrap.style.height = `${cssH}px`;
      ps.wrap.style.setProperty("--scale-factor", String(viewport.scale));

      // Cap backing-store dimensions & total pixels so oversized/high-DPI pages never
      // exceed Chromium/Edge GPU texture limits or render half-black canvases.
      let effectiveDpr = baseDpr;
      if (viewport.width * effectiveDpr > MAX_CANVAS_DIM) {
        effectiveDpr = Math.min(effectiveDpr, MAX_CANVAS_DIM / viewport.width);
      }
      if (viewport.height * effectiveDpr > MAX_CANVAS_DIM) {
        effectiveDpr = Math.min(effectiveDpr, MAX_CANVAS_DIM / viewport.height);
      }
      const totalPixels = viewport.width * viewport.height * effectiveDpr * effectiveDpr;
      if (totalPixels > MAX_CANVAS_PIXELS) {
        effectiveDpr = Math.min(
          effectiveDpr,
          Math.sqrt(MAX_CANVAS_PIXELS / (viewport.width * viewport.height))
        );
      }
      effectiveDpr = Math.max(0.25, effectiveDpr);

      const canvasW = Math.max(1, Math.floor(viewport.width * effectiveDpr));
      const canvasH = Math.max(1, Math.floor(viewport.height * effectiveDpr));
      ps.canvas.width = canvasW;
      ps.canvas.height = canvasH;
      ps.canvas.style.width = `${cssW}px`;
      ps.canvas.style.height = `${cssH}px`;

      const ctx = ps.canvas.getContext("2d");
      if (!ctx) return;
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, canvasW, canvasH);
      const task = page.render({
        canvasContext: ctx,
        viewport,
        background: "#ffffff",
        transform: effectiveDpr !== 1 ? [effectiveDpr, 0, 0, effectiveDpr, 0, 0] : null,
      });
      entry.activeRenderTasks.add(task);
      try {
        await task.promise;
        if (version !== entry.renderVersion || !entry.pdfDoc) return;
        ps.rendered = true;
      } finally {
        entry.activeRenderTasks.delete(task);
      }

      // Render selectable PDF.js text layer for native text selection & copying
      if (
        version === entry.renderVersion &&
        entry.pdfDoc &&
        ps.textLayerDiv &&
        typeof pdfjsLib.TextLayer === "function"
      ) {
        ps.textLayerDiv.innerHTML = "";
        const textLayer = new pdfjsLib.TextLayer({
          textContentSource: page.streamTextContent(),
          container: ps.textLayerDiv,
          viewport,
        });
        entry.activeRenderTasks.add(textLayer);
        try {
          await textLayer.render();
        } finally {
          entry.activeRenderTasks.delete(textLayer);
        }
      }
    } catch {
      // ignore cancelled page renders
    } finally {
      ps.rendering = false;
    }
  };

  // Lazily render pages as they enter the scroll viewport (+450px lookahead)
  const observer = new IntersectionObserver(
    (entries) => {
      if (version !== entry.renderVersion) return;
      for (const io of entries) {
        if (!io.isIntersecting) continue;
        const ps = pageSlots.get(io.target);
        if (ps) {
          observer.unobserve(io.target);
          drawPage(ps);
        }
      }
    },
    { root: entry.scroller, rootMargin: "450px 0px" }
  );
  entry.pageObserver = observer;

  // Always eagerly render the current visible page (and page 1 for instant pre-warmed switching)
  const eagerPages = new Set([1, entry.currentPage || 1, Math.min(numPages, (entry.currentPage || 1) + 1)]);
  for (const [wrap, ps] of pageSlots.entries()) {
    if (eagerPages.has(ps.pageNum)) {
      drawPage(ps);
    } else {
      observer.observe(wrap);
    }
  }

  if (version === entry.renderVersion && activePreviewEntry === entry) {
    updateVisiblePdfPage(entry);
    updatePdfToolbar(entry);
  }
}

function getOrCreatePreviewSlot(file) {
  const cacheId = previewCacheKey(file, activeTabId);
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
      if (oldEntry !== activePreviewEntry) {
        disposePreviewEntry(oldEntry);
        previewCache.delete(oldId);
        break;
      }
    }
  }

  const slot = document.createElement("div");
  slot.className = "preview-slot";

  const bytes = portfolio.file_bytes(file.key);
  const entry = {
    slot,
    blobUrl: null,
    key: file.key,
    type: "other",
    pdfDoc: null,
    numPages: 1,
    currentPage: 1,
    zoomMode: "fit",
    scale: 1,
    renderedWidth: 0,
    renderVersion: 0,
    scroller: null,
    pagesWrap: null,
    pdfBody: null,
    thumbsPane: null,
    bookmarksPane: null,
    bookmarksTabBtn: null,
    sidebarOpen: false,
    thumbsRendered: false,
    thumbsRendering: false,
    bookmarkCount: 0,
    scrollTop: 0,
    scrollLeft: 0,
  };

  const isDocx =
    file.mime_type === "application/vnd.openxmlformats-officedocument.wordprocessingml.document" ||
    file.name.toLowerCase().endsWith(".docx");

  let pdfPreviewBytes = null;
  if (file.mime_type === "application/pdf") {
    pdfPreviewBytes = bytes;
  } else if (isDocx && portfolio && typeof portfolio.preview_as_pdf === "function") {
    try {
      pdfPreviewBytes = portfolio.preview_as_pdf(file.key);
    } catch {
      pdfPreviewBytes = null;
    }
  }

  if (pdfPreviewBytes) {
    entry.type = "pdf";
    const pdfBody = document.createElement("div");
    pdfBody.className = "pdf-body";

    const sidebar = document.createElement("div");
    sidebar.className = "pdf-sidebar";

    const sidebarTabs = document.createElement("div");
    sidebarTabs.className = "pdf-sidebar-tabs";
    const pagesTabBtn = document.createElement("button");
    pagesTabBtn.type = "button";
    pagesTabBtn.className = "pdf-sidebar-tab active";
    pagesTabBtn.textContent = "Pages";
    const bookmarksTabBtn = document.createElement("button");
    bookmarksTabBtn.type = "button";
    bookmarksTabBtn.className = "pdf-sidebar-tab";
    bookmarksTabBtn.textContent = "Bookmarks";
    sidebarTabs.appendChild(pagesTabBtn);
    sidebarTabs.appendChild(bookmarksTabBtn);

    const thumbsPane = document.createElement("div");
    thumbsPane.className = "pdf-sidebar-pane active";
    const bookmarksPane = document.createElement("div");
    bookmarksPane.className = "pdf-sidebar-pane";
    bookmarksPane.innerHTML = `<div class="pdf-bookmarks-empty">No bookmarks in this PDF.</div>`;

    pagesTabBtn.addEventListener("click", () => {
      pagesTabBtn.classList.add("active");
      bookmarksTabBtn.classList.remove("active");
      thumbsPane.classList.add("active");
      bookmarksPane.classList.remove("active");
      renderPdfThumbnails(entry);
    });
    bookmarksTabBtn.addEventListener("click", () => {
      bookmarksTabBtn.classList.add("active");
      pagesTabBtn.classList.remove("active");
      bookmarksPane.classList.add("active");
      thumbsPane.classList.remove("active");
    });

    sidebar.appendChild(sidebarTabs);
    sidebar.appendChild(thumbsPane);
    sidebar.appendChild(bookmarksPane);

    const scroller = document.createElement("div");
    scroller.className = "pdf-scroller";
    const pagesWrap = document.createElement("div");
    pagesWrap.className = "pdf-pages";
    pagesWrap.innerHTML = `<div class="pdf-status">Rendering PDF…</div>`;
    scroller.appendChild(pagesWrap);
    pdfBody.appendChild(sidebar);
    pdfBody.appendChild(scroller);
    slot.appendChild(pdfBody);

    entry.pdfBody = pdfBody;
    entry.thumbsPane = thumbsPane;
    entry.bookmarksPane = bookmarksPane;
    entry.bookmarksTabBtn = bookmarksTabBtn;
    entry.scroller = scroller;
    entry.pagesWrap = pagesWrap;
    attachPdfInteractions(entry);

    const loadingTask = pdfjsLib.getDocument({
      data: pdfPreviewBytes.slice(),
      isEvalSupported: false,
    });
    loadingTask.promise
      .then((pdfDoc) => {
        if (!previewCache.has(cacheId)) {
          pdfDoc.destroy().catch(() => {});
          return;
        }
        entry.pdfDoc = pdfDoc;
        entry.numPages = pdfDoc.numPages;
        pdfDoc
          .getOutline()
          .then((outline) => {
            if (previewCache.has(cacheId)) {
              renderPdfBookmarks(entry, outline);
            }
          })
          .catch(() => {});
        if (entry.sidebarOpen) {
          renderPdfThumbnails(entry);
        }
        return renderPdfPages(entry);
      })
      .catch((err) => {
        if (previewCache.has(cacheId)) {
          pagesWrap.innerHTML = `<div class="pdf-status">Unable to render PDF: ${escapeHtml(err)}</div>`;
        }
      });
  } else if (file.mime_type.startsWith("image/")) {
    entry.type = "image";
    const blob = new Blob([bytes], { type: file.mime_type });
    entry.blobUrl = URL.createObjectURL(blob);
    const img = document.createElement("img");
    img.src = entry.blobUrl;
    img.alt = file.name;
    slot.appendChild(img);
  } else if (
    file.mime_type.startsWith("text/") ||
    file.mime_type === "application/json" ||
    file.mime_type === "application/xml"
  ) {
    entry.type = "text";
    const pre = document.createElement("pre");
    pre.textContent = new TextDecoder().decode(bytes);
    slot.appendChild(pre);
  } else {
    slot.innerHTML = `<div class="empty-state">Binary attachment (${escapeHtml(file.mime_type)}, ${formatBytes(file.size)})</div>`;
  }

  $("preview-stage").appendChild(slot);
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
    // Pre-warm only the next file (if modest in size) so large portfolios don't spike GPU canvas memory
    const nextFile = siblings[idx + 1];
    if (nextFile && nextFile.size <= 10 * 1024 * 1024) {
      const id = previewCacheKey(nextFile, activeTabId);
      if (!previewCache.has(id) && previewCache.size < MAX_CACHED_PREVIEWS) {
        try {
          getOrCreatePreviewSlot(nextFile);
        } catch {
          // ignore prewarm errors
        }
      }
    }
  }, 180);
}

function getWarningsForFile(file) {
  if (!file) return [];
  if (fileWarnings.has(file.key)) {
    return fileWarnings.get(file.key);
  }
  const lower = file.name.toLowerCase();
  if (lower.endsWith(".doc") && !lower.endsWith(".docx")) {
    const warns = ["legacy .doc format"];
    fileWarnings.set(file.key, warns);
    return warns;
  }
  const isDocx =
    file.mime_type === "application/vnd.openxmlformats-officedocument.wordprocessingml.document" ||
    lower.endsWith(".docx");
  if (isDocx && portfolio && typeof portfolio.docx_warnings_json === "function") {
    try {
      const parsed = JSON.parse(portfolio.docx_warnings_json(file.key));
      fileWarnings.set(file.key, Array.isArray(parsed) ? parsed : []);
      return fileWarnings.get(file.key);
    } catch {
      return [];
    }
  }
  return [];
}

function updatePreviewWarning(file) {
  const banner = $("preview-warning");
  const textEl = $("preview-warning-text");
  if (!banner || !textEl) return;
  if (!file || dismissedWarnings.has(file.key)) {
    banner.classList.add("hidden");
    return;
  }
  const warns = getWarningsForFile(file);
  if (!warns.length) {
    banner.classList.add("hidden");
    return;
  }
  if (warns.length === 1 && warns[0] === "legacy .doc format") {
    textEl.innerHTML =
      "<strong>Legacy .doc format:</strong> Cannot be converted or previewed offline. Export to PDF from Word first, then add the PDF here.";
  } else {
    textEl.innerHTML = `<strong>Complex Word layout detected</strong> (${escapeHtml(warns.join(", "))}): Export to PDF from Word first for exact formatting.`;
  }
  banner.classList.remove("hidden");
}

function renderPreview() {
  prunePreviewCache();
  const file = state.files.find((f) => f.key === selectedFileKey);
  $("preview-empty").classList.toggle("hidden", Boolean(file));
  $("preview-container").classList.toggle("hidden", !file);

  if (activePreviewEntry && activePreviewEntry.scroller) {
    activePreviewEntry.scrollTop = activePreviewEntry.scroller.scrollTop;
    activePreviewEntry.scrollLeft = activePreviewEntry.scroller.scrollLeft;
  }

  if (!file) {
    activePreviewEntry = null;
    for (const entry of previewCache.values()) {
      entry.slot.classList.remove("active");
    }
    updatePdfToolbar(null);
    updatePreviewWarning(null);
    return;
  }

  $("preview-title").textContent = file.name;
  updatePreviewWarning(file);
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
  activePreviewEntry = activeEntry;
  for (const entry of previewCache.values()) {
    entry.slot.classList.toggle("active", entry === activeEntry);
  }
  updatePdfToolbar(activeEntry);

  if (activeEntry.scroller) {
    activeEntry.scroller.scrollTop = activeEntry.scrollTop || 0;
    activeEntry.scroller.scrollLeft = activeEntry.scrollLeft || 0;
  }
  // If viewer pane resized while this PDF was cached in fit mode, smoothly re-fit it
  if (
    activeEntry.type === "pdf" &&
    activeEntry.pdfDoc &&
    activeEntry.zoomMode === "fit" &&
    Math.abs((activeEntry.renderedWidth || 0) - getStageWidth(activeEntry)) > 16
  ) {
    renderPdfPages(activeEntry);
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

async function openPortfolioBytes(bytes, name, sourceUrl = null, { inNewTab = true } = {}) {
  const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  await waitForWasmCheck(3000);
  if (inNewTab) {
    ensureTargetTabForOpen();
  }

  if (wasmAvailable && WasmPortfolioCtor) {
    try {
      clearPreviewCache();
      portfolio = WasmPortfolioCtor.from_bytes(data);
      currentFilename = name || "Portfolio.pdf";
      currentSourceUrl = sourceUrl;
      hasLoadedDocument = true;
      activeFolderId = 0;
      selectedFileKey = null;
      document.body.classList.remove("is-loading-doc");
      refreshState();
      if (state.files.length > 0) {
        selectedFileKey = state.initial_document || state.files[0].key;
        const selFile = state.files.find((f) => f.key === selectedFileKey);
        if (selFile) activeFolderId = selFile.folder_id;
        setViewerDrawerOpen(isMultiFilePortfolio());
        renderFiles();
        renderViewerDrawer();
        renderPreview();
      }
      showToast(`Opened ${currentFilename} (${state.files.length} files)`);
      return;
    } catch (err) {
      // If a regular (non-portfolio) PDF was opened, view it cleanly
      const isPdfHeader =
        data.length >= 5 &&
        data[0] === 0x25 &&
        data[1] === 0x50 &&
        data[2] === 0x44 &&
        data[3] === 0x46 &&
        data[4] === 0x2d;
      if (isPdfHeader) {
        try {
          clearPreviewCache();
          portfolio = new WasmPortfolioCtor();
          currentFilename = name || "Document.pdf";
          currentSourceUrl = sourceUrl;
          hasLoadedDocument = true;
          portfolio.add_file(currentFilename, data, 0, "", true, false, false);
          activeFolderId = 0;
          document.body.classList.remove("is-loading-doc");
          refreshState();
          if (state.files.length > 0) {
            selectedFileKey = state.files[0].key;
            setViewerDrawerOpen(false);
            renderFiles();
            renderViewerDrawer();
            renderPreview();
          }
          showToast(`Opened ${currentFilename}`);
          return;
        } catch {
          // fall through to pure-JS PDF.js fallback
        }
      }
      // Fall through to pure-JS reader if WASM failed unexpectedly
    }
  }

  // Pure-JavaScript PDF & Portfolio reader fallback (viewer-only mode)
  try {
    clearPreviewCache();
    const jsPort = await JsPortfolio.fromBytes(pdfjsLib, data, name || "Document.pdf");
    portfolio = jsPort;
    currentFilename = name || "Document.pdf";
    currentSourceUrl = sourceUrl;
    hasLoadedDocument = true;
    activeFolderId = 0;
    selectedFileKey = null;
    document.body.classList.remove("is-loading-doc");
    refreshState();
    if (state.files.length > 0) {
      selectedFileKey = state.initial_document || state.files[0].key;
      const selFile = state.files.find((f) => f.key === selectedFileKey);
      if (selFile) activeFolderId = selFile.folder_id;
      setViewerDrawerOpen(isMultiFilePortfolio());
      renderFiles();
      renderViewerDrawer();
      renderPreview();
    }
    showToast(
      state.files.length > 1
        ? `Opened ${currentFilename} (${state.files.length} files)`
        : `Opened ${currentFilename}`
    );
  } catch (err) {
    document.body.classList.remove("is-loading-doc");
    showToast(`Failed to open PDF: ${err}`);
  }
}

function filenameFromUrl(rawUrl, contentDisposition = "") {
  if (contentDisposition) {
    const utfMatch = contentDisposition.match(/filename\*\s*=\s*UTF-8''([^;\r\n]+)/i);
    if (utfMatch && utfMatch[1]) {
      try {
        return decodeURIComponent(utfMatch[1].trim());
      } catch {}
    }
    const basicMatch = contentDisposition.match(/filename\s*=\s*"?([^";\r\n]+)"?/i);
    if (basicMatch && basicMatch[1]) {
      return basicMatch[1].trim();
    }
  }
  try {
    const parsed = new URL(rawUrl);
    const seg = parsed.pathname.split("/").filter(Boolean).pop();
    if (seg) {
      const decoded = decodeURIComponent(seg);
      return decoded.toLowerCase().endsWith(".pdf") ? decoded : `${decoded}.pdf`;
    }
  } catch {}
  return "Document.pdf";
}

function showViewerUrlError(msg) {
  const el = $("viewer-url-error");
  if (!el) return;
  if (!msg) {
    el.textContent = "";
    el.classList.add("hidden");
  } else {
    el.textContent = msg;
    el.classList.remove("hidden");
  }
}

async function openPortfolioFromUrl(rawUrl) {
  const trimmed = String(rawUrl || "").trim();
  if (!trimmed) return false;

  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    showViewerUrlError("Please enter a valid http:// or https:// PDF URL.");
    return false;
  }

  const allowedProtocols = isExtensionContext
    ? ["http:", "https:", "file:"]
    : ["http:", "https:"];
  if (!allowedProtocols.includes(parsed.protocol)) {
    showViewerUrlError(
      parsed.protocol === "file:"
        ? "Browsers block websites from reading local file:// paths directly. Install the PdfPort Browser Extension (with “Allow access to file URLs”) or drag & drop the file here."
        : "Only http:// and https:// PDF URLs are supported."
    );
    return false;
  }

  showViewerUrlError("");
  document.body.classList.add("is-loading-doc");
  const loadingText = $("viewer-loading-text");
  if (loadingText) {
    loadingText.textContent = `Loading ${filenameFromUrl(trimmed)}…`;
  }

  try {
    const resp = await fetch(trimmed, {
      credentials: isExtensionContext ? "include" : "omit",
    });
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status} ${resp.statusText}`.trim());
    }
    const buf = await resp.arrayBuffer();
    const fname = filenameFromUrl(trimmed, resp.headers?.get?.("content-disposition") || "");
    await openPortfolioBytes(buf, fname, trimmed);
    return true;
  } catch (err) {
    document.body.classList.remove("is-loading-doc");
    const isCors = err instanceof TypeError || /Failed to fetch|NetworkError/i.test(String(err));
    const msg = isCors
      ? "This server blocked cross-origin browser access (CORS). Use the PdfPort Browser Extension (bypasses CORS and opens PDFs automatically) or download the PDF and drop it here."
      : `Could not load PDF from URL: ${err}`;
    showViewerUrlError(msg);
    showToast(isCors ? "Remote server blocked CORS — use the PdfPort extension or drop the file" : `URL load failed: ${err}`);
    return false;
  }
}

async function addFilesToCurrentFolder(fileList) {
  if (!wasmAvailable || !portfolio || portfolio.isReadOnly) {
    showToast("Editing requires WebAssembly (currently in pure-JS Viewer Mode)");
    return;
  }
  const convertToPdf = $("convert-images-toggle")?.checked ?? true;
  let totalAdded = 0;
  let convertedImages = 0;
  let convertedDocx = 0;
  let unpackedPortfolios = 0;
  const allDocxWarnings = new Set();
  for (const file of fileList) {
    const buf = await file.arrayBuffer();
    const outcome = JSON.parse(
      portfolio.add_file(
        file.name,
        new Uint8Array(buf),
        activeFolderId,
        "",
        true,
        convertToPdf,
        true
      )
    );
    totalAdded += outcome.added_names.length;
    convertedImages += outcome.converted_images || 0;
    convertedDocx += outcome.converted_docx || 0;
    if (Array.isArray(outcome.docx_warnings) && outcome.docx_warnings.length > 0) {
      for (const w of outcome.docx_warnings) allDocxWarnings.add(w);
      for (const addedName of outcome.added_names) {
        const key = activeFolderId > 0 ? `<${activeFolderId}>${addedName}` : addedName;
        fileWarnings.set(key, outcome.docx_warnings);
        dismissedWarnings.delete(key);
      }
    }
    if (outcome.unpacked_portfolio) {
      unpackedPortfolios++;
    }
  }
  refreshState();
  const details = [];
  if (unpackedPortfolios > 0) {
    details.push(`extracted from ${unpackedPortfolios} portfolio${unpackedPortfolios === 1 ? "" : "s"}`);
  }
  if (convertedImages > 0) {
    details.push(`${convertedImages} image${convertedImages === 1 ? "" : "s"} converted to PDF`);
  }
  if (convertedDocx > 0) {
    details.push(`${convertedDocx} Word doc${convertedDocx === 1 ? "" : "s"} converted to PDF`);
  }
  const suffix = details.length ? ` (${details.join(", ")})` : "";
  const warnNote =
    allDocxWarnings.size > 0
      ? ` · ⚠ Complex Word layout detected — export to PDF from Word first for exact formatting`
      : "";
  showToast(`Added ${totalAdded} file(s)${suffix}${warnNote}`);
}

function scheduleActivePdfRefit(delayMs = 80) {
  if (resizeRefitTimer) clearTimeout(resizeRefitTimer);
  resizeRefitTimer = setTimeout(() => {
    if (
      activePreviewEntry &&
      activePreviewEntry.type === "pdf" &&
      activePreviewEntry.pdfDoc &&
      activePreviewEntry.zoomMode === "fit" &&
      Math.abs((activePreviewEntry.renderedWidth || 0) - getStageWidth(activePreviewEntry)) > 10
    ) {
      renderPdfPages(activePreviewEntry);
    }
  }, delayMs);
}

function isStackedLayoutActive() {
  if (window.innerWidth <= 720) return true;
  if (document.body.classList.contains("layout-stacked")) return true;
  if (document.body.classList.contains("layout-side")) return false;
  return window.innerWidth <= 1050;
}

function applySavedSplitSizes() {
  const ws = document.querySelector(".workspace");
  if (!ws) return;
  try {
    const savedSide = parseFloat(localStorage.getItem("pdfport_split_side_px"));
    if (Number.isFinite(savedSide) && savedSide >= 220) {
      const wsRect = ws.getBoundingClientRect();
      const sidebar = document.querySelector(".sidebar");
      const sidebarW = sidebar && getComputedStyle(sidebar).display !== "none" ? sidebar.getBoundingClientRect().width : 0;
      const maxW = Math.max(240, wsRect.width - sidebarW - 230);
      ws.style.setProperty("--inspector-width", `${Math.round(Math.min(savedSide, maxW))}px`);
    }
    const savedStacked = parseFloat(localStorage.getItem("pdfport_split_stacked_px"));
    if (Number.isFinite(savedStacked) && savedStacked >= 160) {
      const wsRect = ws.getBoundingClientRect();
      const maxH = Math.max(200, wsRect.height - 160);
      ws.style.setProperty("--inspector-height", `${Math.round(Math.min(savedStacked, maxH))}px`);
    }
  } catch {
    // ignore storage errors
  }
}

function wireWorkspaceSplitter() {
  const splitter = $("workspace-splitter");
  const ws = document.querySelector(".workspace");
  if (!splitter || !ws) return;

  let dragMode = null;

  splitter.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    dragMode = isStackedLayoutActive() ? "stacked" : "side";
    document.body.classList.add("is-resizing");
    splitter.setPointerCapture(e.pointerId);
    e.preventDefault();
  });

  splitter.addEventListener("pointermove", (e) => {
    if (!dragMode) return;
    const wsRect = ws.getBoundingClientRect();
    if (dragMode === "side") {
      const sidebar = document.querySelector(".sidebar");
      const sidebarW =
        sidebar && getComputedStyle(sidebar).display !== "none"
          ? sidebar.getBoundingClientRect().width
          : 0;
      const minW = 240;
      const maxW = Math.max(minW, wsRect.width - sidebarW - 230);
      const rawW = wsRect.right - e.clientX;
      const clampedW = Math.round(Math.min(maxW, Math.max(minW, rawW)));
      ws.style.setProperty("--inspector-width", `${clampedW}px`);
      try {
        localStorage.setItem("pdfport_split_side_px", String(clampedW));
      } catch {}
    } else {
      const minH = 180;
      const maxH = Math.max(minH, wsRect.height - 150);
      const rawH = wsRect.bottom - e.clientY;
      const clampedH = Math.round(Math.min(maxH, Math.max(minH, rawH)));
      ws.style.setProperty("--inspector-height", `${clampedH}px`);
      try {
        localStorage.setItem("pdfport_split_stacked_px", String(clampedH));
      } catch {}
    }
  });

  const endResize = () => {
    if (!dragMode) return;
    dragMode = null;
    document.body.classList.remove("is-resizing");
    scheduleActivePdfRefit(40);
  };

  splitter.addEventListener("pointerup", endResize);
  splitter.addEventListener("pointercancel", endResize);

  splitter.addEventListener("dblclick", () => {
    if (isStackedLayoutActive()) {
      ws.style.removeProperty("--inspector-height");
      try {
        localStorage.removeItem("pdfport_split_stacked_px");
      } catch {}
    } else {
      ws.style.removeProperty("--inspector-width");
      try {
        localStorage.removeItem("pdfport_split_side_px");
      } catch {}
    }
    scheduleActivePdfRefit(40);
    showToast("Reset pane split to default");
  });

  window.addEventListener("resize", () => {
    applySavedSplitSizes();
    scheduleActivePdfRefit(120);
  });
}

const ACCENT_PRESETS = {
  green: "#107c41",
  blue: "#0f6cbd",
  purple: "#7719aa",
  coral: "#c43e1c",
  teal: "#038387",
  slate: "#3b4754",
};

function hexToRgb(hex) {
  const clean = String(hex || "").replace("#", "");
  if (!/^[0-9a-fA-F]{6}$/.test(clean)) return null;
  return [
    parseInt(clean.slice(0, 2), 16),
    parseInt(clean.slice(2, 4), 16),
    parseInt(clean.slice(4, 6), 16),
  ];
}

function rgbToHex(r, g, b) {
  const clamp = (v) => Math.max(0, Math.min(255, Math.round(v)));
  return (
    "#" +
    [clamp(r), clamp(g), clamp(b)]
      .map((v) => v.toString(16).padStart(2, "0"))
      .join("")
  );
}

function mixRgb(a, b, t) {
  return [
    a[0] + (b[0] - a[0]) * t,
    a[1] + (b[1] - a[1]) * t,
    a[2] + (b[2] - a[2]) * t,
  ];
}

let currentAccentHex = ACCENT_PRESETS.green;
let currentAccentPreset = "green";

function applyAccentColor(hex, presetName = null) {
  const rgb = hexToRgb(hex);
  if (!rgb) return;
  currentAccentHex = rgbToHex(...rgb);
  currentAccentPreset = presetName;

  const isDark = document.body.classList.contains("dark-mode");
  const dark = mixRgb(rgb, [0, 0, 0], 0.24);
  const tint = isDark ? mixRgb(rgb, [24, 27, 32], 0.78) : mixRgb(rgb, [255, 255, 255], 0.89);
  const border = isDark ? mixRgb(rgb, [24, 27, 32], 0.45) : mixRgb(rgb, [255, 255, 255], 0.65);
  const accentText = isDark ? mixRgb(rgb, [255, 255, 255], 0.48) : dark;

  const root = document.documentElement.style;
  root.setProperty("--excel-green", currentAccentHex);
  root.setProperty("--excel-green-dark", rgbToHex(...dark));
  root.setProperty("--excel-green-tint", rgbToHex(...tint));
  root.setProperty("--excel-green-border", rgbToHex(...border));
  root.setProperty("--accent-text", rgbToHex(...accentText));

  const picker = $("custom-accent-input");
  if (picker) picker.value = currentAccentHex;
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", currentAccentHex);

  document.querySelectorAll(".swatch-btn").forEach((btn) => {
    btn.classList.toggle("active", Boolean(presetName && btn.dataset.accent === presetName));
  });

  try {
    localStorage.setItem("pdfport_accent_hex", currentAccentHex);
    if (presetName) {
      localStorage.setItem("pdfport_accent_preset", presetName);
    } else {
      localStorage.removeItem("pdfport_accent_preset");
    }
  } catch {
    // ignore storage errors
  }
}

function setDarkMode(enabled) {
  document.body.classList.toggle("dark-mode", enabled);
  const toggle = $("toggle-dark-mode");
  if (toggle) {
    toggle.checked = enabled;
  }
  applyAccentColor(currentAccentHex, currentAccentPreset);
  try {
    localStorage.setItem("pdfport_dark_mode", enabled ? "1" : "0");
  } catch {
    // ignore storage errors
  }
}

function getPublicViewerBaseUrl() {
  if (
    (window.location.protocol === "https:" || window.location.protocol === "http:") &&
    !window.__PDFPORT_DESKTOP_TOKEN__
  ) {
    return `${window.location.origin}${window.location.pathname}`;
  }
  return "https://cluffa.com/PDFPort/";
}

function detectBrowserExtensionsPage() {
  const ua = navigator.userAgent || "";
  if (/Edg\//i.test(ua)) return { name: "Edge", url: "edge://extensions" };
  if (/Firefox\//i.test(ua)) return { name: "Firefox", url: "about:debugging#/runtime/this-firefox" };
  if (navigator.brave) return { name: "Brave", url: "brave://extensions" };
  return { name: "Chrome", url: "chrome://extensions" };
}

async function copyTextToClipboard(text, successMsg) {
  try {
    await navigator.clipboard.writeText(text);
    showToast(successMsg);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand("copy");
      showToast(successMsg);
    } catch {
      showToast(`Copy manually: ${text}`);
    }
    ta.remove();
  }
}

function openDefaultViewerDialog() {
  const dialog = $("default-viewer-dialog");
  if (!dialog) return;
  $("settings-popover")?.classList.add("hidden");
  $("btn-settings")?.setAttribute("aria-expanded", "false");
  if (typeof dialog.showModal === "function") {
    if (!dialog.open) dialog.showModal();
  } else {
    dialog.setAttribute("open", "");
  }
}

function closeDefaultViewerDialog() {
  const dialog = $("default-viewer-dialog");
  if (!dialog) return;
  if (typeof dialog.close === "function") {
    if (dialog.open) dialog.close();
  } else {
    dialog.removeAttribute("open");
  }
}

function wireDefaultViewerSetup() {
  // Keep lightweight offline cache SW for regular web visits (never in extension or desktop app)
  if (!window.__PDFPORT_DESKTOP_TOKEN__ && !isExtensionContext && "serviceWorker" in navigator) {
    setTimeout(() => {
      navigator.serviceWorker.register("./sw.js").catch(() => {});
    }, 1500);
  }

  const baseUrl = getPublicViewerBaseUrl();
  const bookmarkletCode = `javascript:void(window.open(${JSON.stringify(baseUrl + "?url=")}+encodeURIComponent(location.href),'_blank'))`;
  const templateUrl = `${baseUrl}?url=https://example.com/document.pdf`;
  const browserInfo = detectBrowserExtensionsPage();

  const bmLink = $("bookmarklet-link");
  if (bmLink) {
    bmLink.href = bookmarkletCode;
    bmLink.addEventListener("click", (e) => {
      e.preventDefault();
      showToast("Drag “Open in PdfPort” to your Bookmarks Bar (or click Copy Bookmarklet Code)");
    });
  }

  $("btn-copy-bookmarklet")?.addEventListener("click", () => {
    copyTextToClipboard(bookmarkletCode, "Copied bookmarklet code to clipboard");
  });

  const tplEl = $("viewer-url-template");
  if (tplEl) {
    tplEl.textContent = templateUrl;
  }
  $("btn-copy-url-template")?.addEventListener("click", () => {
    copyTextToClipboard(`${baseUrl}?url=`, "Copied viewer URL prefix to clipboard");
  });

  const copyExtBtn = $("btn-copy-ext-page");
  const extPageLabel = $("ext-page-label");
  if (copyExtBtn) {
    copyExtBtn.textContent = `Copy ${browserInfo.url}`;
    copyExtBtn.addEventListener("click", () => {
      copyTextToClipboard(browserInfo.url, `Copied ${browserInfo.url} — paste it into your address bar`);
    });
  }
  if (extPageLabel) {
    extPageLabel.textContent = browserInfo.url;
  }

  const dlExtBtn = $("btn-download-ext");
  if (dlExtBtn && (isExtensionContext || window.__PDFPORT_DESKTOP_TOKEN__)) {
    dlExtBtn.href = "https://cluffa.com/PDFPort/pdfport-extension.zip";
    dlExtBtn.target = "_blank";
    dlExtBtn.rel = "noopener noreferrer";
  }

  // If running inside the packaged extension, reflect active state cleanly
  if (isExtensionContext) {
    $("ext-active-banner")?.classList.remove("hidden");
    const navLabel = $("btn-default-viewer-label");
    if (navLabel) navLabel.textContent = "Default Active ✓";
    const hint = $("default-viewer-hint");
    if (hint) hint.textContent = "PdfPort Browser Extension is active for browser PDFs.";
  }

  $("btn-default-viewer")?.addEventListener("click", openDefaultViewerDialog);
  $("btn-landing-default")?.addEventListener("click", openDefaultViewerDialog);
  $("btn-open-default-dialog")?.addEventListener("click", openDefaultViewerDialog);
  $("btn-close-default-dialog")?.addEventListener("click", closeDefaultViewerDialog);
  $("btn-done-default-dialog")?.addEventListener("click", closeDefaultViewerDialog);

  const dialog = $("default-viewer-dialog");
  dialog?.addEventListener("click", (e) => {
    if (e.target === dialog) {
      closeDefaultViewerDialog();
    }
  });
}

function wireViewerDropAndShortcuts() {
  const overlay = $("viewer-drop-overlay");
  let dragDepth = 0;

  const isExternalFileDrag = (e) =>
    viewerMode &&
    !draggedFileKey &&
    e.dataTransfer &&
    Array.from(e.dataTransfer.types || []).includes("Files");

  window.addEventListener("dragenter", (e) => {
    if (!isExternalFileDrag(e)) return;
    e.preventDefault();
    dragDepth++;
    overlay?.classList.remove("hidden");
  });

  window.addEventListener("dragover", (e) => {
    if (!isExternalFileDrag(e)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
  });

  window.addEventListener("dragleave", (e) => {
    if (!viewerMode || draggedFileKey) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) {
      overlay?.classList.add("hidden");
    }
  });

  window.addEventListener("drop", async (e) => {
    if (!viewerMode || draggedFileKey) return;
    const files = e.dataTransfer?.files;
    if (!files || !files.length) return;
    e.preventDefault();
    dragDepth = 0;
    overlay?.classList.add("hidden");

    const first = files[0];
    const pdfFiles = Array.from(files).filter(
      (f) => f.name.toLowerCase().endsWith(".pdf") || f.type === "application/pdf"
    );
    if (pdfFiles.length === files.length && pdfFiles.length > 0) {
      for (const pdfFile of pdfFiles) {
        await openPortfolioBytes(await pdfFile.arrayBuffer(), pdfFile.name);
      }
    } else if (first.name.toLowerCase().endsWith(".pdf") || first.type === "application/pdf") {
      await openPortfolioBytes(await first.arrayBuffer(), first.name);
      if (files.length > 1 && wasmAvailable && !portfolio?.isReadOnly) {
        await addFilesToCurrentFolder(Array.from(files).slice(1));
      }
    } else if (wasmAvailable && WasmPortfolioCtor) {
      // Non-PDF files dropped -> create a fresh portfolio in a tab and show them
      ensureTargetTabForOpen();
      clearPreviewCache();
      portfolio = new WasmPortfolioCtor();
      currentFilename = "Portfolio.pdf";
      currentSourceUrl = null;
      hasLoadedDocument = true;
      activeFolderId = 0;
      selectedFileKey = null;
      await addFilesToCurrentFolder(files);
      if (state.files.length > 0) {
        selectedFileKey = state.files[0].key;
        setViewerDrawerOpen(isMultiFilePortfolio());
        renderFiles();
        renderViewerDrawer();
        renderPreview();
      }
    } else {
      showToast("Pure-JS Viewer Mode supports PDF files and PDF Portfolios");
    }
  });

  // Keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    const dialogOpen = Boolean($("default-viewer-dialog")?.open);
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "o") {
      e.preventDefault();
      $("open-portfolio-input")?.click();
      return;
    }
    if (dialogOpen) return;

    const tag = (e.target?.tagName || "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select" || e.target?.isContentEditable) {
      return;
    }

    if (e.altKey && !e.ctrlKey && !e.metaKey && e.key >= "1" && e.key <= "9") {
      const idx = parseInt(e.key, 10) - 1;
      if (openTabs[idx]) {
        e.preventDefault();
        activateTab(openTabs[idx].id);
      }
      return;
    }

    if (e.key.toLowerCase() === "e" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      setViewerMode(!viewerMode);
    } else if (activePreviewEntry && activePreviewEntry.type === "pdf" && !e.ctrlKey && !e.metaKey) {
      if (e.key === "+" || e.key === "=") {
        $("btn-zoom-in")?.click();
      } else if (e.key === "-") {
        $("btn-zoom-out")?.click();
      } else if (e.key === "0") {
        $("btn-zoom-fit")?.click();
      }
    }
  });
}

async function tryLoadUrlParam() {
  const params = new URLSearchParams(window.location.search);
  let targetUrl = params.get("src") || params.get("url");
  if (!targetUrl && window.location.hash.startsWith("#url=")) {
    targetUrl = decodeURIComponent(window.location.hash.slice(5));
  }
  if (!targetUrl) return false;
  const input = $("viewer-url-input");
  if (input) input.value = targetUrl;
  return await openPortfolioFromUrl(targetUrl);
}

async function tryLoadDesktopInitialFile() {
  if (!window.__PDFPORT_DESKTOP_TOKEN__ || !window.__PDFPORT_INITIAL_FILE__) {
    return false;
  }
  try {
    const resp = await fetch("/__initial.pdf", {
      headers: { "X-PdfPort-Token": window.__PDFPORT_DESKTOP_TOKEN__ },
    });
    if (!resp.ok) return false;
    const buf = await resp.arrayBuffer();
    await openPortfolioBytes(buf, window.__PDFPORT_INITIAL_FILE__);
    return true;
  } catch {
    return false;
  }
}

function wireSettingsMenu() {
  const btn = $("btn-settings");
  const pop = $("settings-popover");
  if (!btn || !pop) return;

  const setOpen = (open) => {
    pop.classList.toggle("hidden", !open);
    btn.setAttribute("aria-expanded", String(open));
  };

  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    setOpen(pop.classList.contains("hidden"));
  });

  pop.addEventListener("click", (e) => e.stopPropagation());
  document.addEventListener("click", () => setOpen(false));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") setOpen(false);
  });

  for (const sw of document.querySelectorAll(".swatch-btn")) {
    sw.addEventListener("click", () => {
      const name = sw.dataset.accent;
      if (ACCENT_PRESETS[name]) {
        applyAccentColor(ACCENT_PRESETS[name], name);
      }
    });
  }

  $("custom-accent-input")?.addEventListener("input", (e) => {
    applyAccentColor(e.target.value, null);
  });
}

function setSimpleView(enabled) {
  document.body.classList.toggle("simple-view", enabled);
  const toggle = $("toggle-simple-view");
  if (toggle) {
    toggle.checked = enabled;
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
  applySavedSplitSizes();
  scheduleActivePdfRefit(60);
}

function setLayoutMode(mode) {
  const isSide = mode === "side";
  document.body.classList.toggle("layout-side", isSide);
  document.body.classList.toggle("layout-stacked", !isSide);
  const toggle = $("toggle-stacked-layout");
  if (toggle) {
    toggle.checked = !isSide;
  }
  try {
    localStorage.setItem("pdfport_layout_mode", isSide ? "side" : "stacked");
  } catch {
    // ignore storage restrictions
  }
  applySavedSplitSizes();
  scheduleActivePdfRefit(60);
}

function wireEvents() {
  $("toggle-dark-mode")?.addEventListener("change", (e) => {
    setDarkMode(e.target.checked);
  });

  $("toggle-simple-view")?.addEventListener("change", (e) => {
    setSimpleView(e.target.checked);
  });

  $("toggle-stacked-layout")?.addEventListener("change", (e) => {
    setLayoutMode(e.target.checked ? "stacked" : "side");
  });

  $("open-portfolio-input").addEventListener("change", async (e) => {
    const files = Array.from(e.target.files || []);
    if (!files.length) return;
    for (const file of files) {
      const buf = await file.arrayBuffer();
      await openPortfolioBytes(buf, file.name);
    }
    e.target.value = "";
  });

  $("btn-new-tab")?.addEventListener("click", () => {
    openNewBlankTab();
  });

  $("doc-tabs-list")?.addEventListener(
    "wheel",
    (e) => {
      if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
        $("doc-tabs-list").scrollLeft += e.deltaY;
      }
    },
    { passive: true }
  );

  $("btn-toggle-edit")?.addEventListener("click", () => {
    setViewerMode(false);
  });

  $("btn-landing-edit")?.addEventListener("click", () => {
    setViewerMode(false);
  });

  $("btn-drawer-edit")?.addEventListener("click", () => {
    setViewerMode(false);
  });

  $("btn-exit-edit")?.addEventListener("click", () => {
    setViewerMode(true);
  });

  $("btn-viewer-files")?.addEventListener("click", () => {
    setViewerDrawerOpen(!viewerDrawerOpen);
  });

  $("btn-close-viewer-drawer")?.addEventListener("click", () => {
    setViewerDrawerOpen(false);
  });

  $("viewer-url-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const url = $("viewer-url-input")?.value || "";
    await openPortfolioFromUrl(url);
  });

  $("btn-new").addEventListener("click", () => {
    if (!wasmAvailable || !WasmPortfolioCtor) {
      showToast("Creating portfolios requires WebAssembly");
      return;
    }
    ensureTargetTabForOpen();
    clearPreviewCache();
    portfolio = new WasmPortfolioCtor();
    currentFilename = "NewPortfolio.pdf";
    currentSourceUrl = null;
    hasLoadedDocument = true;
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

  $("btn-dismiss-warning")?.addEventListener("click", () => {
    if (selectedFileKey) {
      dismissedWarnings.add(selectedFileKey);
    }
    $("preview-warning")?.classList.add("hidden");
  });

  $("btn-pdf-sidebar")?.addEventListener("click", () => {
    if (!activePreviewEntry || activePreviewEntry.type !== "pdf") return;
    activePreviewEntry.sidebarOpen = !activePreviewEntry.sidebarOpen;
    activePreviewEntry.pdfBody?.classList.toggle("sidebar-open", activePreviewEntry.sidebarOpen);
    if (activePreviewEntry.sidebarOpen) {
      renderPdfThumbnails(activePreviewEntry);
    }
    updatePdfToolbar(activePreviewEntry);
    scheduleActivePdfRefit(30);
  });

  $("btn-zoom-in")?.addEventListener("click", () => {
    if (!activePreviewEntry || activePreviewEntry.type !== "pdf") return;
    activePreviewEntry.zoomMode = "custom";
    activePreviewEntry.scale = Math.min(MAX_ZOOM_SCALE, (activePreviewEntry.scale || 1) * 1.2);
    renderPdfPages(activePreviewEntry);
  });

  $("btn-zoom-out")?.addEventListener("click", () => {
    if (!activePreviewEntry || activePreviewEntry.type !== "pdf") return;
    activePreviewEntry.zoomMode = "custom";
    activePreviewEntry.scale = Math.max(MIN_ZOOM_SCALE, (activePreviewEntry.scale || 1) / 1.2);
    renderPdfPages(activePreviewEntry);
  });

  $("btn-zoom-fit")?.addEventListener("click", () => {
    if (!activePreviewEntry || activePreviewEntry.type !== "pdf") return;
    activePreviewEntry.zoomMode = "fit";
    renderPdfPages(activePreviewEntry);
  });

  wireWorkspaceSplitter();
  wireSettingsMenu();
  wireDefaultViewerSetup();
  wireViewerDropAndShortcuts();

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
  const params = new URLSearchParams(window.location.search);
  const forceJsOnly = params.get("js") === "1" || typeof WebAssembly === "undefined";
  const wantEdit = !forceJsOnly && (params.get("mode") === "edit" || window.location.hash === "#edit");

  // Always start with a working pure-JS empty tab and wire ALL UI controls immediately
  // so buttons never break even if WebAssembly is blocked by a browser or corporate policy.
  const initialTab = createTabRecord();
  openTabs.push(initialTab);
  loadTabStateIntoGlobals(initialTab);
  viewerMode = !wantEdit;
  document.body.classList.toggle("viewer-mode", viewerMode);
  wireEvents();

  try {
    if (localStorage.getItem("pdfport_dark_mode") === "1") {
      document.body.classList.add("dark-mode");
      const dmToggle = $("toggle-dark-mode");
      if (dmToggle) dmToggle.checked = true;
    }
    const savedPreset = localStorage.getItem("pdfport_accent_preset");
    const savedHex = localStorage.getItem("pdfport_accent_hex");
    if (savedPreset && ACCENT_PRESETS[savedPreset]) {
      applyAccentColor(ACCENT_PRESETS[savedPreset], savedPreset);
    } else if (savedHex) {
      applyAccentColor(savedHex, null);
    } else {
      applyAccentColor(ACCENT_PRESETS.green, "green");
    }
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

  refreshState();

  // Initialize optional Rust/WASM editor engine asynchronously with pure-JS viewer fallback
  wasmInitPromise = initWasmEngine(forceJsOnly);

  if (await tryLoadDesktopInitialFile()) {
    return;
  }
  if (await tryLoadUrlParam()) {
    return;
  }

  await wasmInitPromise;
  if (wantEdit && wasmAvailable) {
    setViewerMode(false);
  }
  document.body.classList.remove("is-loading-doc");
}

main();

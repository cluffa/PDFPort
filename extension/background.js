const FALLBACK_WEB_VIEWER = "https://cluffa.com/PDFPort/";
const BYPASS_HASH = "pdfport-bypass=1";

async function getViewerBaseUrl() {
  try {
    const cached = await chrome.storage.session.get("viewerBaseUrl");
    if (cached.viewerBaseUrl) {
      return cached.viewerBaseUrl;
    }
  } catch {
    // session storage unavailable in older contexts; continue
  }

  const bundledUrl = chrome.runtime.getURL("viewer/index.html");
  let resolved = FALLBACK_WEB_VIEWER;
  try {
    const resp = await fetch(bundledUrl, { method: "HEAD" });
    if (resp.ok) {
      resolved = bundledUrl;
    }
  } catch {
    resolved = FALLBACK_WEB_VIEWER;
  }

  try {
    await chrome.storage.session.set({ viewerBaseUrl: resolved });
  } catch {
    // ignore
  }
  return resolved;
}

async function buildViewerUrl(targetUrl, mode = "view") {
  const base = await getViewerBaseUrl();
  const sep = base.includes("?") ? "&" : "?";
  const paramName = base.startsWith("http") ? "url" : "src";
  const modeSuffix = mode === "edit" ? "&mode=edit" : "";
  if (!targetUrl) {
    return mode === "edit" ? `${base}${sep}mode=edit` : base;
  }
  return `${base}${sep}${paramName}=${encodeURIComponent(targetUrl)}${modeSuffix}`;
}

function isViewerUrl(url) {
  if (!url) return false;
  const extRoot = chrome.runtime.getURL("");
  return url.startsWith(extRoot) || url.startsWith(FALLBACK_WEB_VIEWER);
}

function hasBypassMarker(url) {
  if (!url) return false;
  return url.includes(`#${BYPASS_HASH}`) || url.includes(`&${BYPASS_HASH}`);
}

function looksLikePdfUrl(url) {
  if (!url || isViewerUrl(url) || hasBypassMarker(url)) return false;
  try {
    const parsed = new URL(url);
    if (!["http:", "https:", "file:"].includes(parsed.protocol)) return false;
    return /\.pdf$/i.test(decodeURIComponent(parsed.pathname));
  } catch {
    return false;
  }
}

async function isInterceptionEnabled() {
  try {
    const { enabled = true } = await chrome.storage.local.get({ enabled: true });
    return Boolean(enabled);
  } catch {
    return true;
  }
}

async function updateActionBadge(enabled) {
  try {
    await chrome.action.setBadgeText({ text: enabled ? "" : "OFF" });
    if (!enabled) {
      await chrome.action.setBadgeBackgroundColor({ color: "#605e5c" });
    }
  } catch {
    // ignore badge errors
  }
}

async function flashBadge(text, color = "#107c41") {
  try {
    await chrome.action.setBadgeText({ text });
    await chrome.action.setBadgeBackgroundColor({ color });
    setTimeout(async () => {
      const enabled = await isInterceptionEnabled();
      await updateActionBadge(enabled);
    }, 1500);
  } catch {
    // ignore
  }
}

async function registerContextMenus() {
  try {
    await chrome.contextMenus.removeAll();
    chrome.contextMenus.create({
      id: "open-link-in-pdfport",
      title: "Open link in PdfPort",
      contexts: ["link"],
    });
    chrome.contextMenus.create({
      id: "open-page-in-pdfport",
      title: "Open this PDF in PdfPort",
      contexts: ["page"],
    });
  } catch {
    // ignore duplicate/unsupported contextMenu errors
  }
}

chrome.runtime.onInstalled.addListener(async () => {
  const { enabled } = await chrome.storage.local.get("enabled");
  if (typeof enabled !== "boolean") {
    await chrome.storage.local.set({ enabled: true });
  }
  await updateActionBadge(enabled !== false);
  await registerContextMenus();
});

chrome.runtime.onStartup.addListener(async () => {
  const enabled = await isInterceptionEnabled();
  await updateActionBadge(enabled);
});

// Intercept direct .pdf navigations (including local file:///*.pdf when allowed)
chrome.tabs.onUpdated.addListener(async (tabId, changeInfo) => {
  const candidateUrl = changeInfo.url;
  if (!candidateUrl || !looksLikePdfUrl(candidateUrl)) return;
  if (!(await isInterceptionEnabled())) return;

  try {
    const viewerUrl = await buildViewerUrl(candidateUrl);
    await chrome.tabs.update(tabId, { url: viewerUrl });
  } catch {
    // tab may have closed before redirect
  }
});

// Intercept URLs without a .pdf extension that respond with Content-Type: application/pdf
chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (details.tabId < 0 || details.type !== "main_frame") return;
    if (isViewerUrl(details.url) || hasBypassMarker(details.url)) return;

    const headers = details.responseHeaders || [];
    let isPdf = false;
    let isAttachment = false;
    for (const h of headers) {
      const name = (h.name || "").toLowerCase();
      const val = (h.value || "").toLowerCase();
      if (name === "content-type" && val.includes("application/pdf")) {
        isPdf = true;
      }
      if (name === "content-disposition" && val.includes("attachment")) {
        isAttachment = true;
      }
    }
    if (!isPdf || isAttachment) return;

    (async () => {
      if (!(await isInterceptionEnabled())) return;
      try {
        const viewerUrl = await buildViewerUrl(details.url);
        await chrome.tabs.update(details.tabId, { url: viewerUrl });
      } catch {
        // ignore if tab was closed
      }
    })();
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] },
  ["responseHeaders"]
);

// Context menu click handler with user confirmation feedback
chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  const targetUrl = info.menuItemId === "open-link-in-pdfport" ? info.linkUrl : info.pageUrl || tab?.url;
  if (!targetUrl) return;
  try {
    const viewerUrl = await buildViewerUrl(targetUrl);
    await chrome.tabs.create({ url: viewerUrl });
    await flashBadge("OPEN");
  } catch {
    await flashBadge("ERR", "#c50f1f");
  }
});

// Message bridge for popup UI
chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  (async () => {
    try {
      if (message?.type === "GET_STATUS") {
        const enabled = await isInterceptionEnabled();
        const viewerBase = await getViewerBaseUrl();
        const isBundled = !viewerBase.startsWith("http");
        sendResponse({ ok: true, enabled, isBundled, viewerBase });
        return;
      }
      if (message?.type === "SET_ENABLED") {
        const enabled = Boolean(message.enabled);
        await chrome.storage.local.set({ enabled });
        await updateActionBadge(enabled);
        sendResponse({ ok: true, enabled });
        return;
      }
      if (message?.type === "OPEN_TAB_IN_VIEWER") {
        const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
        if (!tab?.url || isViewerUrl(tab.url)) {
          const blankUrl = await buildViewerUrl("", message.mode || "view");
          await chrome.tabs.create({ url: blankUrl });
          sendResponse({ ok: true });
          return;
        }
        const viewerUrl = await buildViewerUrl(tab.url, message.mode || "view");
        await chrome.tabs.update(tab.id, { url: viewerUrl });
        sendResponse({ ok: true });
        return;
      }
      if (message?.type === "OPEN_BLANK") {
        const blankUrl = await buildViewerUrl("", message.mode || "view");
        await chrome.tabs.create({ url: blankUrl });
        sendResponse({ ok: true });
        return;
      }
      sendResponse({ ok: false, error: "Unknown message type" });
    } catch (err) {
      sendResponse({ ok: false, error: String(err) });
    }
  })();
  return true;
});

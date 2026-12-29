const $ = (id) => document.getElementById(id);

function setStatus(msg) {
  const el = $("popup-status");
  if (el) el.textContent = msg || "";
}

async function initPopup() {
  try {
    const status = await chrome.runtime.sendMessage({ type: "GET_STATUS" });
    if (status?.ok) {
      $("toggle-enabled").checked = Boolean(status.enabled);
      const pill = $("mode-pill");
      if (pill) {
        pill.textContent = status.isBundled ? "Offline Viewer" : "Web Viewer";
      }
    }
  } catch (err) {
    setStatus(`Error: ${err}`);
  }

  try {
    const allowed = await new Promise((resolve) => {
      if (chrome.extension?.isAllowedFileSchemeAccess) {
        chrome.extension.isAllowedFileSchemeAccess(resolve);
      } else {
        resolve(false);
      }
    });
    const badge = $("file-access-badge");
    const hint = $("file-access-hint");
    const settingsBtn = $("btn-ext-settings");
    if (allowed) {
      badge.textContent = "Enabled ✓";
      badge.classList.remove("pill-muted");
      hint.textContent = "Local file:// PDFs opened in your browser will open in PdfPort.";
      settingsBtn.textContent = "Manage Extension Settings";
    } else {
      badge.textContent = "Off";
      badge.classList.add("pill-muted");
      hint.textContent =
        "Turn on “Allow access to file URLs” in extension settings so local PDFs open in PdfPort too.";
    }
  } catch {
    // Firefox or restricted context
  }

  $("toggle-enabled").addEventListener("change", async (e) => {
    const enabled = e.target.checked;
    const res = await chrome.runtime.sendMessage({ type: "SET_ENABLED", enabled });
    if (res?.ok) {
      setStatus(enabled ? "PdfPort default viewer enabled" : "Paused — using browser default viewer");
    }
  });

  $("btn-ext-settings").addEventListener("click", async () => {
    const isEdge = /Edg\//i.test(navigator.userAgent);
    const scheme = isEdge ? "edge" : "chrome";
    const url = `${scheme}://extensions/?id=${chrome.runtime.id}`;
    try {
      await chrome.tabs.create({ url });
      window.close();
    } catch {
      setStatus(`Open ${url}`);
    }
  });

  $("btn-open-current").addEventListener("click", async () => {
    await chrome.runtime.sendMessage({ type: "OPEN_TAB_IN_VIEWER", mode: "view" });
    window.close();
  });

  $("btn-open-viewer").addEventListener("click", async () => {
    await chrome.runtime.sendMessage({ type: "OPEN_BLANK", mode: "view" });
    window.close();
  });

  $("btn-open-editor").addEventListener("click", async () => {
    await chrome.runtime.sendMessage({ type: "OPEN_BLANK", mode: "edit" });
    window.close();
  });
}

initPopup();

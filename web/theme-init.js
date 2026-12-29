(function () {
  try {
    var b = document.body;
    var params = new URLSearchParams(window.location.search);
    var hash = window.location.hash || "";
    var forceJs = params.get("js") === "1" || typeof WebAssembly === "undefined";
    var startInEdit = !forceJs && (params.get("mode") === "edit" || hash === "#edit");

    if (forceJs) {
      b.classList.add("js-only-mode");
    }
    if (!startInEdit) {
      b.classList.add("viewer-mode", "is-empty");
    }

    var hasIncomingDoc =
      Boolean(params.get("url") || params.get("src")) ||
      Boolean(window.__PDFPORT_INITIAL_FILE__);
    if (hasIncomingDoc) {
      b.classList.add("is-loading-doc");
    }

    if (localStorage.getItem("pdfport_dark_mode") === "1") {
      b.classList.add("dark-mode");
    }
    if (localStorage.getItem("pdfport_simple_view") === "1") {
      b.classList.add("simple-view");
    }
    var layout = localStorage.getItem("pdfport_layout_mode");
    if (layout === "stacked") b.classList.add("layout-stacked");
    else if (layout === "side" || window.innerWidth > 850) b.classList.add("layout-side");
    else b.classList.add("layout-stacked");

    var hex = localStorage.getItem("pdfport_accent_hex");
    if (hex && /^#[0-9a-fA-F]{6}$/.test(hex)) {
      document.documentElement.style.setProperty("--excel-green", hex);
    }
  } catch (e) {}
})();

const CACHE_NAME = "pdfport-v0.2.2";
const CORE_PRECACHE_ASSETS = [
  "./",
  "./index.html",
  "./theme-init.js",
  "./styles.css",
  "./app.js",
  "./js-portfolio.js",
  "./icon-192.png",
  "./icon-512.png",
  "./vendor/pdf.min.js",
  "./vendor/pdf.worker.min.js",
];
const OPTIONAL_WASM_ASSETS = [
  "./pkg/pdfport_wasm.js",
  "./pkg/pdfport_wasm_bg.wasm",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then(async (cache) => {
        await cache.addAll(CORE_PRECACHE_ASSETS).catch(() => {});
        // Cache WASM assets best-effort so locked-down networks never break SW install
        await Promise.allSettled(OPTIONAL_WASM_ASSETS.map((url) => cache.add(url)));
      })
      .then(() => self.skipWaiting())
      .catch(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k)))
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.includes("/__")) return;
  if (url.pathname.endsWith(".zip")) return;

  // Network-first so updates deploy immediately, with offline cache fallback
  event.respondWith(
    fetch(req)
      .then((resp) => {
        if (resp && resp.ok) {
          const clone = resp.clone();
          caches.open(CACHE_NAME).then((cache) => cache.put(req, clone)).catch(() => {});
        }
        return resp;
      })
      .catch(() => caches.match(req))
  );
});

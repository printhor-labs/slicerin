// Keeps the app in the browser, so that it also starts without a network.
//
// Everything belongs to the version of one index.html, which names the script and the program with
// a hash of their content. A new page is stored only after all its files.
const CACHE = `slicerin@${new URL(self.registration.scope).pathname}`;
const INDEX = new URL("./", self.registration.scope).href;
const FIXED = [
  "worker.js",
  "update.js",
  "text-view.js",
  "install.js",
  "phone.js",
  "camera.js",
  "serial.js",
  "manifest.webmanifest",
  "icons/slicerin-icon.svg",
  "icons/icon-192.png",
  "icons/icon-512.png",
  "icons/icon-maskable-512.png",
  "icons/apple-touch-icon.png",
];

async function store(response) {
  const text = await response.clone().text();
  const cache = await caches.open(CACHE);
  const old = await cache.match(INDEX);
  if (old && (await old.text()) === text) return;
  const hashed = [...new Set(text.match(/[\w-]+-[0-9a-f]{8,}(_bg)?\.(js|wasm)/g) ?? [])];
  const files = [...hashed, ...FIXED].map((path) => new URL(path, INDEX).href);
  await cache.addAll(files.map((url) => new Request(url, { cache: "no-cache" })));
  await cache.put(INDEX, response);
  // Another page may still use the version before, whose files the server does not have any more.
  // They go the next time.
  const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  if (pages.length > 1) return;
  for (const { url } of await cache.keys()) {
    if (url !== INDEX && !files.includes(url)) await cache.delete(url);
  }
}

async function page(event) {
  try {
    // Asks the server, or a copy of the browser could hide a new version for some minutes.
    const response = await fetch(event.request, { cache: "no-cache" });
    if (response.ok) event.waitUntil(store(response.clone()));
    return response;
  } catch (error) {
    const stored = await caches.match(INDEX);
    if (stored) return stored;
    throw error;
  }
}

self.addEventListener("install", (event) => {
  self.skipWaiting();
  event.waitUntil(fetch(INDEX, { cache: "no-cache" }).then(store));
});

self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || !request.url.startsWith(self.registration.scope)) return;
  if (request.mode === "navigate") {
    event.respondWith(page(event));
  } else if (FIXED.some((path) => request.url === new URL(path, INDEX).href)) {
    // The same name can have another content in a new version.
    event.respondWith(fetch(request, { cache: "no-cache" }).catch(async (error) => {
      const stored = await caches.match(request);
      if (stored) return stored;
      throw error;
    }));
  } else {
    event.respondWith(caches.match(request).then((stored) => stored ?? fetch(request)));
  }
});

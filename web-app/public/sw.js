// Vahikosha service worker: keeps the app itself on the phone so it opens with no signal.
// It never caches the API: money and party data offline live only in the encrypted store.
//
// On install it saves the page and every file the page needs (the built script and styles named
// in index.html, the fonts and images those styles use, the icons), so even a phone that has
// opened Vahikosha only once can reload it with no signal. After each online visit the same is
// done again in the background, so a new version's files are saved too.
const CACHE = "vk-app-v2";

const sameOrigin = (u) => {
  try {
    const url = new URL(u, self.location.origin);
    return url.origin === self.location.origin && !url.pathname.startsWith("/api") ? url.pathname : null;
  } catch {
    return null;
  }
};

/** Brand files the app shows from its code (not named in index.html). */
const LOGOS = ["/vahikosha-mark.svg", "/vahikosha-horizontal.svg", "/vahikosha-horizontal-dark.svg"];

/** Files named in a page: scripts, styles, preloads and icons. */
function filesInPage(html) {
  const out = new Set();
  for (const m of html.matchAll(/<(?:script|link)\b[^>]*?\b(?:src|href)=["']([^"']+)["']/gi)) {
    const p = sameOrigin(m[1]);
    if (p && p !== "/") out.add(p);
  }
  return [...out];
}

/** Files named in a style sheet with url(...): fonts and images. */
function filesInCss(css, base) {
  const out = new Set();
  for (const m of css.matchAll(/url\(\s*["']?([^"')]+)["']?\s*\)/gi)) {
    if (m[1].startsWith("data:")) continue;
    const p = sameOrigin(new URL(m[1], new URL(base, self.location.origin)).href);
    if (p) out.add(p);
  }
  return [...out];
}

/** Save the page and what it needs. The page and its scripts and styles must all be saved (or
 *  the install fails and is tried again later); fonts and images are saved when they can be. */
async function precache(html) {
  const cache = await caches.open(CACHE);
  if (html == null) {
    const res = await fetch("/index.html", { cache: "no-store" });
    if (!res.ok) throw new Error(`index.html: ${res.status}`);
    html = await res.clone().text();
    await cache.put("/index.html", res.clone());
    await cache.put("/", res);
  }
  const files = filesInPage(html);
  const needed = files.filter((f) => /\.(m?js|css)$/.test(f));
  const missing = [];
  for (const f of needed) if (!(await cache.match(f))) missing.push(f);
  await cache.addAll(missing);
  const extra = [...files.filter((f) => !needed.includes(f)), ...LOGOS];
  for (const f of needed.filter((x) => x.endsWith(".css"))) {
    const res = await cache.match(f);
    if (res) extra.push(...filesInCss(await res.text(), f));
  }
  await Promise.allSettled(
    [...new Set(extra)].map(async (f) => {
      if (await cache.match(f)) return;
      const res = await fetch(f);
      if (res.ok) await cache.put(f, res);
    }),
  );
}

self.addEventListener("install", (e) => {
  e.waitUntil(precache(null).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys().then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k)))).then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (e) => {
  const req = e.request;
  const url = new URL(req.url);
  if (req.method !== "GET" || url.origin !== self.location.origin || url.pathname.startsWith("/api")) return;
  if (req.mode === "navigate") {
    // Fresh page when online; the saved one when not.
    e.respondWith(
      fetch(req)
        .then((res) => {
          if (res.ok) {
            const copy = res.clone();
            const text = res.clone().text();
            e.waitUntil(
              caches
                .open(CACHE)
                .then((c) => c.put("/index.html", copy))
                .then(() => text)
                .then((html) => precache(html))
                .catch(() => undefined),
            );
          }
          return res;
        })
        .catch(() => caches.match("/index.html", { ignoreVary: true }).then((r) => r || caches.match("/", { ignoreVary: true }))),
    );
    return;
  }
  if (url.pathname.startsWith("/assets/") || url.pathname.startsWith("/icons/") || /\.(svg|woff2?|png)$/.test(url.pathname)) {
    // Built files have a hash in their name, so a saved copy never goes stale. The page asks for
    // its script and styles with crossorigin (an Origin header); the copy saved at install was
    // fetched without one, so a "Vary: Origin" answer must not stop it being used.
    e.respondWith(
      caches.match(req, { ignoreVary: true }).then(
        (hit) =>
          hit ||
          fetch(req).then((res) => {
            if (res.ok) {
              const copy = res.clone();
              caches.open(CACHE).then((c) => c.put(req, copy));
            }
            return res;
          }),
      ),
    );
  }
});

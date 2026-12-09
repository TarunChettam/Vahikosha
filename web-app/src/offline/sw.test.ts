// The service worker (public/sw.js) is a plain script; it is run here with stand-ins for the
// browser's cache and network, to check that a first install saves everything the app needs.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const src = readFileSync(new URL("../../public/sw.js", import.meta.url), "utf8");
const page = `<!doctype html><html><head>
<link rel="icon" type="image/svg+xml" href="/vahikosha-mark.svg" />
<link rel="apple-touch-icon" href="/icons/128x128@2x.png" />
<script type="module" crossorigin src="/assets/index-DNIyRXyY.js"></script>
<link rel="stylesheet" crossorigin href="/assets/index-VVeQI4z8.css">
<script src="https://elsewhere.example/x.js"></script>
</head><body><div id="root"></div></body></html>`;
const css = `@font-face{src:url(/assets/inter-latin-wght-normal-Dx4kXJAl.woff2) format("woff2")}.a{background:url("data:image/png;base64,AA")}.b{background:url(./logo.svg)}`;

function load(files: Record<string, string>) {
  const store = new Map<string, string>();
  const fetched: string[] = [];
  const res = (body: string, ok = true) => ({ ok, status: ok ? 200 : 404, clone() { return res(body, ok); }, text: async () => body });
  const cache = {
    put: async (k: string, r: { text: () => Promise<string> }) => void store.set(k, await r.text()),
    match: async (k: string) => (store.has(k) ? res(store.get(k)!) : undefined),
    addAll: async (ks: string[]) => {
      for (const k of ks) {
        if (!(k in files)) throw new Error(`missing ${k}`);
        store.set(k, files[k]!);
        fetched.push(k);
      }
    },
  };
  const self = { location: { origin: "https://vk.example" }, addEventListener: () => undefined, skipWaiting: () => undefined, clients: { claim: () => undefined } };
  const fetch = async (u: string) => {
    fetched.push(u);
    return u in files ? res(files[u]!) : res("", false);
  };
  const api = new Function("self", "caches", "fetch", `${src}\nreturn { filesInPage, filesInCss, precache };`)(self, { open: async () => cache }, fetch);
  return { api, store, fetched };
}

describe("the service worker saves the whole app on first install", () => {
  it("finds the scripts, styles and icons a page names, on this site only", () => {
    const { api } = load({});
    expect(api.filesInPage(page)).toEqual(["/vahikosha-mark.svg", "/icons/128x128@2x.png", "/assets/index-DNIyRXyY.js", "/assets/index-VVeQI4z8.css"]);
    expect(api.filesInCss(css, "/assets/index-VVeQI4z8.css")).toEqual(["/assets/inter-latin-wght-normal-Dx4kXJAl.woff2", "/assets/logo.svg"]);
  });

  it("saves the page, its script and styles, and the fonts and icons they use", async () => {
    const files = {
      "/index.html": page, "/assets/index-DNIyRXyY.js": "js", "/assets/index-VVeQI4z8.css": css,
      "/assets/inter-latin-wght-normal-Dx4kXJAl.woff2": "font", "/vahikosha-mark.svg": "svg", "/icons/128x128@2x.png": "png",
      "/vahikosha-horizontal.svg": "logo", "/vahikosha-horizontal-dark.svg": "logo-dark",
    };
    const { api, store } = load(files);
    await api.precache(null);
    expect([...store.keys()].sort()).toEqual(["/", "/assets/index-DNIyRXyY.js", "/assets/index-VVeQI4z8.css", "/assets/inter-latin-wght-normal-Dx4kXJAl.woff2", "/icons/128x128@2x.png", "/index.html", "/vahikosha-horizontal-dark.svg", "/vahikosha-horizontal.svg", "/vahikosha-mark.svg"]);
    expect(store.get("/")).toBe(page);
  });

  it("fails the install when the script or styles cannot be saved (it is tried again later)", async () => {
    const { api } = load({ "/index.html": page, "/assets/index-VVeQI4z8.css": css });
    await expect(api.precache(null)).rejects.toThrow(/index-DNIyRXyY\.js/);
  });

  it("never saves the API", () => {
    const { api } = load({});
    expect(api.filesInPage(`<script src="/api/v1/x.js"></script>`)).toEqual([]);
  });
});

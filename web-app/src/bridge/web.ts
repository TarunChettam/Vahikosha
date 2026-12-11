// The browser side of Vahikosha: this browser's device key, pairing, sign-in and API calls.
//
// The device key is a P-256 key pair made by the browser (WebCrypto) with the private key marked
// not exportable, so page scripts can use it to sign but can never read it out. It is kept in
// this site's IndexedDB. The Owner approves the device once; after that every sign-in proves
// it is this same browser. The sign-in token lives only for this browser tab (sessionStorage).

import { Bridge, BridgeError, SavedLink, Status } from "./types";

const DB = "vahikosha";
const STORE = "device";
const LINK_KEY = "vk-link";
const TOKEN_KEY = "vk-token";

type DeviceKey = { privateKey: CryptoKey; publicRaw: Uint8Array };

function idb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new BridgeError("no_storage", "This browser cannot keep a device key. Use a normal (not private) window."));
      return;
    }
    const req = indexedDB.open(DB, 1);
    req.onupgradeneeded = () => req.result.createObjectStore(STORE);
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(new BridgeError("no_storage", "This browser cannot keep a device key. Use a normal (not private) window."));
  });
}

async function idbGet<T>(key: string): Promise<T | undefined> {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const r = db.transaction(STORE, "readonly").objectStore(STORE).get(key);
    r.onsuccess = () => resolve(r.result as T | undefined);
    r.onerror = () => reject(r.error);
  });
}

async function idbPut(key: string, value: unknown): Promise<void> {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite");
    tx.objectStore(STORE).put(value, key);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

async function idbDelete(key: string): Promise<void> {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, "readwrite");
    tx.objectStore(STORE).delete(key);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

let cached: DeviceKey | null = null;

async function deviceKey(): Promise<DeviceKey> {
  if (cached) return cached;
  const saved = await idbGet<DeviceKey>("key");
  if (saved?.privateKey && saved.publicRaw) {
    cached = saved;
    return saved;
  }
  const alg = { name: "ECDSA", namedCurve: "P-256" } as const;
  // extractable = false: the private key can sign but never be read out.
  const kp = await crypto.subtle.generateKey(alg, false, ["sign", "verify"]);
  const publicRaw = new Uint8Array(await crypto.subtle.exportKey("raw", kp.publicKey));
  const key = { privateKey: kp.privateKey, publicRaw };
  await idbPut("key", key);
  cached = key;
  return key;
}

const b64 = (bytes: Uint8Array) => {
  let s = "";
  bytes.forEach((b) => (s += String.fromCharCode(b)));
  return btoa(s);
};

/** WebCrypto signs as r||s; the server expects DER. */
export function derFromRaw(raw: Uint8Array): Uint8Array {
  const int = (b: Uint8Array) => {
    let i = 0;
    while (i < b.length - 1 && b[i] === 0) i++;
    let v = b.slice(i);
    if (v[0]! & 0x80) v = Uint8Array.from([0, ...v]);
    return Uint8Array.from([0x02, v.length, ...v]);
  };
  const r = int(raw.slice(0, 32));
  const s = int(raw.slice(32));
  return Uint8Array.from([0x30, r.length + s.length, ...r, ...s]);
}

async function sign(message: string) {
  const k = await deviceKey();
  const sig = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, k.privateKey, new TextEncoder().encode(message));
  return b64(derFromRaw(new Uint8Array(sig)));
}

const publicKeyB64 = async () => b64((await deviceKey()).publicRaw);

async function shortId() {
  const h = new Uint8Array(await crypto.subtle.digest("SHA-256", (await deviceKey()).publicRaw as BufferSource));
  const hex = Array.from(h.slice(0, 4), (b) => b.toString(16).padStart(2, "0")).join("").toUpperCase();
  return `${hex.slice(0, 4)}-${hex.slice(4)}`;
}

function store(kind: "local" | "session") {
  try {
    return kind === "local" ? window.localStorage : window.sessionStorage;
  } catch {
    return null;
  }
}

const getLink = (): SavedLink | null => {
  try {
    return JSON.parse(store("local")?.getItem(LINK_KEY) ?? "null");
  } catch {
    return null;
  }
};
const setLink = (l: SavedLink | null) => {
  const s = store("local");
  if (!s) return;
  if (l) s.setItem(LINK_KEY, JSON.stringify(l));
  else s.removeItem(LINK_KEY);
};
const getToken = () => store("session")?.getItem(TOKEN_KEY) ?? null;
const setToken = (t: string | null) => {
  const s = store("session");
  if (!s) return;
  if (t) s.setItem(TOKEN_KEY, t);
  else s.removeItem(TOKEN_KEY);
};

/** Called when the server says the sign-in is no longer valid. */
export const onSignedOut = { handler: null as null | (() => void) };

async function http<T>(method: string, path: string, body?: unknown, auth = true, raw?: { body: Blob; type: string; headers?: Record<string, string> }): Promise<T> {
  const headers: Record<string, string> = {};
  if (raw) Object.assign(headers, raw.headers ?? {}, { "content-type": raw.type });
  else if (body !== undefined) headers["content-type"] = "application/json";
  const token = getToken();
  if (auth && token) headers.authorization = `Bearer ${token}`;
  let resp: Response;
  try {
    resp = await fetch(`/api/v1${path}`, {
      method,
      headers,
      body: raw ? raw.body : body === undefined ? undefined : JSON.stringify(body),
      credentials: "omit",
      cache: "no-store",
    });
  } catch {
    throw new BridgeError("network", "Cannot reach Vahikosha. Check your internet connection and try again.");
  }
  const text = await resp.text();
  let v: any = null;
  try {
    v = text ? JSON.parse(text) : null;
  } catch {
    v = null;
  }
  if (!resp.ok) {
    if (resp.status === 401 && auth && token) {
      setToken(null);
      onSignedOut.handler?.();
    }
    throw new BridgeError(v?.error ?? "error", v?.message ?? resp.statusText, resp.status);
  }
  return v as T;
}

function browserName() {
  const ua = navigator.userAgent;
  const b = /Edg\//.test(ua) ? "Edge" : /Firefox\//.test(ua) ? "Firefox" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const os = /Android/.test(ua) ? "Android phone" : /iPhone|iPad/.test(ua) ? "iPhone" : /Windows/.test(ua) ? "Windows PC" : /Mac OS X/.test(ua) ? "Mac" : "computer";
  return `${b} on ${os}`;
}

const deviceInfo = async (name: string) => ({
  name,
  platform: "browser",
  os_version: navigator.userAgent.slice(0, 200),
  app_version: "web",
  public_key: await publicKeyB64(),
});

export const webBridge: Bridge = {
  async status(): Promise<Status> {
    return {
      device_short_id: await shortId(),
      suggested_device_name: browserName(),
      link: getLink(),
      signed_in: getToken() !== null,
    };
  },
  probe: () => http("GET", "/health", undefined, false),
  async runSetup(req) {
    const pk = await publicKeyB64();
    const out = await http<any>(
      "POST",
      "/setup",
      {
        organisation_name: req.organisation_name,
        server_name: req.server_name,
        workspace: req.workspace,
        more_workspaces: req.more_workspaces ?? [],
        companies_view: req.companies_view,
        owner: {
          login_id: req.owner_login_id,
          display_name: req.owner_display_name,
          password: req.owner_password,
          email: req.owner_email,
          mobile: req.owner_mobile,
        },
        device: await deviceInfo(req.device_name),
        signature: await sign(`vahikosha-pair-v1:SETUP:${pk}`),
        setup_code: req.setup_code,
      },
      false,
    );
    setLink({ device_id: out.device_id, workspace_name: req.workspace.name, status: "active", last_login_id: req.owner_login_id.trim().toLowerCase() });
    return out;
  },
  async pairDevice(code, deviceName) {
    let c = code.replace(/[^a-z0-9]/gi, "").toUpperCase();
    if (c.length === 10) c = `${c.slice(0, 5)}-${c.slice(5)}`;
    const out = await http<any>(
      "POST",
      "/pair",
      {
        code: c,
        device: await deviceInfo(deviceName),
        signature: await sign(`vahikosha-pair-v1:${c}:${await publicKeyB64()}`),
      },
      false,
    );
    setLink({ device_id: out.device_id, workspace_name: out.workspace_name, status: out.status, last_login_id: null });
    return out;
  },
  async signIn(loginId, password, appCode) {
    const link = getLink();
    if (!link) throw new BridgeError("not_linked", "Connect this device to Vahikosha first.");
    const { nonce } = await http<{ nonce: string }>("GET", "/auth/challenge", undefined, false);
    const out = await http<any>(
      "POST",
      "/auth/login",
      {
        login_id: loginId,
        password,
        device_id: link.device_id,
        nonce,
        signature: await sign(`vahikosha-login-v1:${nonce}`),
        app_code: appCode?.replace(/\s/g, "") || null,
      },
      false,
    );
    setToken(out.token);
    setLink({ ...link, status: "active", last_login_id: loginId.trim().toLowerCase() });
    return out;
  },
  async signOut() {
    if (getToken()) await http("POST", "/auth/logout", {}).catch(() => undefined);
    setToken(null);
  },
  api: (method, path, body) => {
    if (!getToken()) return Promise.reject(new BridgeError("not_signed_in", "Please sign in again."));
    return http(method, path, body);
  },
  async download(path) {
    const token = getToken();
    if (!token) throw new BridgeError("not_signed_in", "Please sign in again.");
    const resp = await fetch(`/api/v1${path}`, { headers: { authorization: `Bearer ${token}` }, credentials: "omit", cache: "no-store" });
    if (!resp.ok) throw new BridgeError("error", "The file could not be opened.", resp.status);
    return resp.blob();
  },
  upload: (path, body, contentType, extra) => {
    if (!getToken()) return Promise.reject(new BridgeError("not_signed_in", "Please sign in again."));
    return http("POST", path, undefined, true, { body, type: contentType, headers: extra });
  },
  async forgetDevice() {
    setToken(null);
    setLink(null);
    cached = null;
    await idbDelete("key").catch(() => undefined);
  },
};

// Browser-only bridge for `npm run dev` previews. It talks to a Vahikosha server running on
// this same computer through the Vite proxy, and keeps a throwaway device key in the browser.
// It is never included in the desktop build, where all of this happens in Rust.

import { Bridge, BridgeError, Endpoint, SavedLink, Status } from "./types";

const KEY_STORE = "vk-dev-device-key";
const LINK_STORE = "vk-dev-link";
let token: string | null = null;

const b64 = (buf: ArrayBuffer | Uint8Array) => {
  const bytes = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
  let s = "";
  bytes.forEach((b) => (s += String.fromCharCode(b)));
  return btoa(s);
};

async function deviceKey(): Promise<CryptoKeyPair> {
  const saved = localStorage.getItem(KEY_STORE);
  const alg = { name: "ECDSA", namedCurve: "P-256" } as const;
  if (saved) {
    const { priv, pub } = JSON.parse(saved);
    return {
      privateKey: await crypto.subtle.importKey("jwk", priv, alg, true, ["sign"]),
      publicKey: await crypto.subtle.importKey("jwk", pub, alg, true, ["verify"]),
    };
  }
  const kp = await crypto.subtle.generateKey(alg, true, ["sign", "verify"]);
  const priv = await crypto.subtle.exportKey("jwk", kp.privateKey);
  const pub = await crypto.subtle.exportKey("jwk", kp.publicKey);
  localStorage.setItem(KEY_STORE, JSON.stringify({ priv, pub }));
  return kp;
}

async function publicKeyB64() {
  return b64(await crypto.subtle.exportKey("raw", (await deviceKey()).publicKey));
}

// WebCrypto returns r||s; the server expects DER.
function derFromRaw(raw: Uint8Array): Uint8Array {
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
  const sig = await crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    (await deviceKey()).privateKey,
    new TextEncoder().encode(message),
  );
  return b64(derFromRaw(new Uint8Array(sig)));
}

async function shortId() {
  const raw = await crypto.subtle.exportKey("raw", (await deviceKey()).publicKey);
  const h = new Uint8Array(await crypto.subtle.digest("SHA-256", raw));
  const hex = Array.from(h.slice(0, 4), (b) => b.toString(16).padStart(2, "0")).join("").toUpperCase();
  return `${hex.slice(0, 4)}-${hex.slice(4)}`;
}

const getLink = (): SavedLink | null => JSON.parse(localStorage.getItem(LINK_STORE) ?? "null");
const setLink = (l: SavedLink | null) =>
  l ? localStorage.setItem(LINK_STORE, JSON.stringify(l)) : localStorage.removeItem(LINK_STORE);

async function http<T>(method: string, path: string, body?: unknown, auth = true): Promise<T> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["content-type"] = "application/json";
  if (auth && token) headers.authorization = `Bearer ${token}`;
  let resp: Response;
  try {
    resp = await fetch(`/api/v1${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch (e) {
    throw new BridgeError("network", `cannot reach the office server (${String(e)})`);
  }
  const text = await resp.text();
  const v = text ? JSON.parse(text) : null;
  if (!resp.ok) throw new BridgeError(v?.error ?? "error", v?.message ?? resp.statusText, resp.status);
  return v as T;
}

const deviceInfo = async (name: string) => ({
  name,
  platform: "windows",
  os_version: "browser-dev",
  app_version: "0.1.0",
  public_key: await publicKeyB64(),
});

const devEndpoint: Endpoint = { base_url: "http://127.0.0.1:8470", cert_sha256: null };

export const devBridge: Bridge = {
  kind: "browser-dev",
  async status(): Promise<Status> {
    return {
      device_short_id: await shortId(),
      suggested_device_name: "Browser preview",
      link: getLink(),
      signed_in: token !== null,
    };
  },
  probe: () => http("GET", "/health", undefined, false),
  async runSetup(req) {
    const pk = await publicKeyB64();
    const out = await http<any>("POST", "/setup", {
      organisation_name: req.organisation_name,
      server_name: req.server_name,
      workspace: req.workspace,
      owner: {
        login_id: req.owner_login_id,
        display_name: req.owner_display_name,
        password: req.owner_password,
        email: req.owner_email,
        mobile: req.owner_mobile,
      },
      device: await deviceInfo(req.device_name),
      signature: await sign(`vahikosha-pair-v1:SETUP:${pk}`),
    }, false);
    setLink({ endpoint: devEndpoint, device_id: out.device_id, workspace_name: req.workspace.name, status: "active", last_login_id: req.owner_login_id.toLowerCase() });
    return out;
  },
  async pairDevice(endpoint, code, deviceName) {
    let c = code.replace(/[^a-z0-9]/gi, "").toUpperCase();
    if (c.length === 10) c = `${c.slice(0, 5)}-${c.slice(5)}`;
    const out = await http<any>("POST", "/pair", {
      code: c,
      device: await deviceInfo(deviceName),
      signature: await sign(`vahikosha-pair-v1:${c}:${await publicKeyB64()}`),
    }, false);
    setLink({ endpoint, device_id: out.device_id, workspace_name: out.workspace_name, status: out.status, last_login_id: null });
    return out;
  },
  async signIn(loginId, password, appCode) {
    const link = getLink();
    if (!link) throw new BridgeError("not_linked", "Connect this PC to the office server first.");
    const { nonce } = await http<{ nonce: string }>("GET", "/auth/challenge", undefined, false);
    const out = await http<any>("POST", "/auth/login", {
      login_id: loginId,
      password,
      device_id: link.device_id,
      nonce,
      signature: await sign(`vahikosha-login-v1:${nonce}`),
      app_code: appCode?.replace(/\s/g, "") || null,
    }, false);
    token = out.token;
    setLink({ ...link, status: "active", last_login_id: loginId.trim().toLowerCase() });
    return out;
  },
  async signOut() {
    if (token) await http("POST", "/auth/logout", {}).catch(() => undefined);
    token = null;
  },
  api: (method, path, body) => {
    if (!token) return Promise.reject(new BridgeError("not_signed_in", "Please sign in again."));
    return http(method, path, body);
  },
  async forgetServer() {
    token = null;
    setLink(null);
  },
};

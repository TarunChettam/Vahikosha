// Offline work on a phone: the collector's parties and bills, the salesperson's parties, products,
// prices and invoices, and receipts, follow-up notes, orders and return requests written with no
// signal, kept until they reach the server (the sending rules are in outbox.ts).
//
// Everything is kept in this browser's IndexedDB, encrypted (AES-GCM) with a key made from the
// person's password (PBKDF2, 310,000 rounds). The key is never stored on its own: while signed in,
// a copy that cannot be exported is kept until sign-out; with no signal and no sign-in, the
// password unlocks it again. Each entry carries an ID made on the phone, so sending it twice
// still makes one entry.

import { Api, flushOutbox, FlushResult, OutboxItem, SentItem, Upload, withItem, withoutItemAndFollowers } from "./outbox";
import { isPhoto, PHOTO_MIME, withPhoto, withReplacedDoc } from "./photos";
import { withPurchaseScan } from "./purchaseScan";
import type { SalesPack } from "./salesPack";
import { CheckIn, LocalVisit, OutcomeChange, prunedVisits, VisitsPack, withCheckIn, withOutcomeChange, withoutVisitItems } from "./visitsPack";
import { createSignal } from "./sync";

/** Fired when the offline copy has just been opened (after sign-in, or with the password). */
export const unlocked = createSignal<string>();

const DB = "vk-offline";
const STORE = "kv";
const ROUNDS = 310_000;
const CHECK = "vahikosha-offline-v1";

export type PackParty = {
  id: string; name: string; phone: string | null; bills: { bill: string; pending_paise: number; due_date: string | null; overdue_days: number }[];
  /** The same party in the user's other companies: what they owe and what is owed to them, kept apart. */
  other_companies?: { company: string; receivable_paise: number; payable_paise: number }[];
};
export type Pack = {
  made_at: number; today: string; workspace_id: string; workspace_name: string;
  parties: PackParty[]; cash_bank_ledgers: string[]; expense_ledgers: string[]; default_cash_ledger: string | null;
};
export type { OutboxItem, SentItem } from "./outbox";
/** The product catalogue on the phone: products, stock state, and the prices this person may see
 *  (never cost). Photos are kept separately, also encrypted. */
export type CatProduct = {
  id: string; name: string; unit: string | null; gst_rate_bp: number | null; brand: string | null; pack_size: string | null;
  mrp_paise: number | null; description: string | null; category: string | null; group: string | null;
  qty: number | null; stock: "ok" | "low" | "out" | "none"; image_id: string | null; barcode: string | null; other_names: string[];
};
export type CatPrice = { price_paise: number; gst_mode: "with" | "before" };
export type CataloguePack = {
  made_at: number; today: string; workspace_id: string; sees_prices: boolean; products: CatProduct[];
  lists?: { id: string; name: string; gst_mode: "with" | "before"; is_default: boolean; prices: Record<string, CatPrice> }[];
  parties?: { id: string; name: string; lists: string[]; own_prices: Record<string, CatPrice> }[];
};
export type OfflineData = {
  pack: Pack | null; outbox: OutboxItem[]; catalogue?: CataloguePack | null;
  /** Orders and return requests: the salesperson's parties, products, prices and invoices. */
  sales?: SalesPack | null;
  /** Sales documents the server accepted lately, with the number it gave. */
  sent?: SentItem[];
  /** Field visits: today's and tomorrow's plan, and my parties for unplanned visits. */
  visits?: VisitsPack | null;
  /** Visits made on this phone, as last left (until the server's pack has them). */
  my_visits?: LocalVisit[];
  /** The latest version the server gave for each visit made or changed on this phone. */
  visit_versions?: Record<string, number>;
  /** Supplier bills: the company they are scanned into with no signal (purchases.create). */
  purchase_scan?: PurchaseScanPlace | null;
};
export type PurchaseScanPlace = { workspace_id: string; workspace_name: string };

type Meta = { salt: number[]; iv: number[]; check: number[] };
type Blob_ = { iv: number[]; data: number[] };

function db(): Promise<IDBDatabase> {
  return new Promise((ok, fail) => {
    const r = indexedDB.open(DB, 1);
    r.onupgradeneeded = () => r.result.createObjectStore(STORE);
    r.onsuccess = () => ok(r.result);
    r.onerror = () => fail(r.error);
  });
}
async function get<T>(key: string): Promise<T | undefined> {
  const d = await db();
  return new Promise((ok, fail) => {
    const r = d.transaction(STORE).objectStore(STORE).get(key);
    r.onsuccess = () => ok(r.result as T | undefined);
    r.onerror = () => fail(r.error);
  });
}
async function put(key: string, v: unknown): Promise<void> {
  const d = await db();
  return new Promise((ok, fail) => {
    const t = d.transaction(STORE, "readwrite");
    t.objectStore(STORE).put(v, key);
    t.oncomplete = () => ok();
    t.onerror = () => fail(t.error);
  });
}
async function del(key: string): Promise<void> {
  const d = await db();
  return new Promise((ok, fail) => {
    const t = d.transaction(STORE, "readwrite");
    t.objectStore(STORE).delete(key);
    t.oncomplete = () => ok();
    t.onerror = () => fail(t.error);
  });
}

/** Several puts and deletes in one transaction: all happen, or none. */
type Op = { key: string; value: unknown } | { key: string; del: true };
async function writeAll(ops: Op[]): Promise<void> {
  const d = await db();
  return new Promise((ok, fail) => {
    const t = d.transaction(STORE, "readwrite");
    const s = t.objectStore(STORE);
    for (const o of ops) {
      if ("del" in o) s.delete(o.key);
      else s.put(o.value, o.key);
    }
    t.oncomplete = () => ok();
    t.onerror = () => fail(t.error);
    t.onabort = () => fail(t.error ?? new Error("Not saved on this phone."));
  });
}

async function delPrefix(prefix: string): Promise<void> {
  const d = await db();
  return new Promise((ok, fail) => {
    const t = d.transaction(STORE, "readwrite");
    t.objectStore(STORE).delete(IDBKeyRange.bound(prefix, `${prefix}\uffff`));
    t.oncomplete = () => ok();
    t.onerror = () => fail(t.error);
  });
}

const enc = new TextEncoder();
const dec = new TextDecoder();
const norm = (login: string) => login.trim().toLowerCase();

async function derive(password: string, salt: Uint8Array): Promise<CryptoKey> {
  const base = await crypto.subtle.importKey("raw", enc.encode(password), "PBKDF2", false, ["deriveKey"]);
  return crypto.subtle.deriveKey({ name: "PBKDF2", hash: "SHA-256", salt: salt as BufferSource, iterations: ROUNDS }, base, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
}
async function seal(key: CryptoKey, text: string): Promise<Blob_> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, enc.encode(text)));
  return { iv: [...iv], data: [...data] };
}
async function open_(key: CryptoKey, b: Blob_): Promise<string> {
  const out = await crypto.subtle.decrypt({ name: "AES-GCM", iv: new Uint8Array(b.iv) }, key, new Uint8Array(b.data));
  return dec.decode(out);
}

let live: { login: string; key: CryptoKey } | null = null;

/** After a sign-in: make (or check) this person's offline key from their password. */
export async function prepare(login: string, password: string): Promise<void> {
  const l = norm(login);
  try {
    const meta = await get<Meta>(`meta:${l}`);
    if (meta) {
      const key = await derive(password, new Uint8Array(meta.salt));
      try {
        if ((await open_(key, { iv: meta.iv, data: meta.check })) === CHECK) {
          live = { login: l, key };
          await put("session", live);
          unlocked.emit(l);
          return;
        }
      } catch {
        // The password changed since: the old copy cannot be read with the new password.
      }
      // Work still waiting to be sent is never thrown away: it is kept, locked with the old
      // password, until the person opens it with that password (see unlockOld). Offline photos
      // (photo:<login>:<id>) stay too, sealed with the old key until then.
      const old = await get<Blob_>(`data:${l}`);
      if (old) await put(`locked:${l}:${Date.now()}`, { meta, data: old });
      await del(`data:${l}`);
      await del(`pending:${l}`);
      await delPrefix(`thumb:${l}:`);
    }
    const salt = crypto.getRandomValues(new Uint8Array(16));
    const key = await derive(password, salt);
    const check = await seal(key, CHECK);
    await put(`meta:${l}`, { salt: [...salt], iv: check.iv, check: check.data });
    live = { login: l, key };
    await put("session", live);
    unlocked.emit(l);
  } catch {
    live = null; // Offline work is a convenience; sign-in goes on without it.
  }
}

/** Unlock with the password: with no signal, or signed in while the copy was locked. `keep`
 *  keeps the key until sign-out, as after a sign-in. A wrong password changes nothing. */
export async function unlock(login: string, password: string, keep = false): Promise<boolean> {
  const l = norm(login);
  const meta = await get<Meta>(`meta:${l}`);
  if (!meta) return false;
  const key = await derive(password, new Uint8Array(meta.salt));
  try {
    if ((await open_(key, { iv: meta.iv, data: meta.check })) !== CHECK) return false;
  } catch {
    return false;
  }
  live = { login: l, key };
  if (keep) await put("session", live).catch(() => undefined);
  unlocked.emit(l);
  return true;
}

async function current(): Promise<{ login: string; key: CryptoKey } | null> {
  if (live) return live;
  const s = await get<{ login: string; key: CryptoKey }>("session").catch(() => undefined);
  live = s ?? null;
  return live;
}

export const sameLogin = (a: string | null | undefined, b: string | null | undefined) => !!a && !!b && norm(a) === norm(b);

/** Is the offline copy open for this person (not someone else who used this phone)? */
export async function unlockedFor(login: string | null | undefined): Promise<boolean> {
  return sameLogin((await current())?.login, login);
}

/** What waits in the outbox, readable while the copy is locked: only the counts are kept in the
 *  clear (never what was written), so a locked phone can still say "work waiting to send". */
export type Pending = { waiting: number; refused: number };
export async function pendingCount(login: string | null | undefined): Promise<Pending> {
  if (!login) return { waiting: 0, refused: 0 };
  const v = await get<Pending>(`pending:${norm(login)}`).catch(() => undefined);
  return v ?? { waiting: 0, refused: 0 };
}

/** Who the open offline copy belongs to (null when locked). */
export async function currentLogin(): Promise<string | null> {
  return (await current())?.login ?? null;
}

export async function isUnlocked() {
  return (await current()) !== null;
}

/** On sign-out the session copy of the key goes; the encrypted data stays for next time. */
export async function lock() {
  live = null;
  await del("session").catch(() => undefined);
}

export async function hasData(login: string | null | undefined): Promise<boolean> {
  if (!login) return false;
  return !!(await get(`data:${norm(login)}`).catch(() => undefined));
}

export async function load(): Promise<OfflineData> {
  try {
    return await loadStrict();
  } catch {
    return { pack: null, outbox: [] };
  }
}

/** Like load, but a copy that cannot be read is an error, so a save never writes over it. */
async function loadStrict(): Promise<OfflineData> {
  const c = await current();
  if (!c) return { pack: null, outbox: [] };
  const b = await get<Blob_>(`data:${c.login}`);
  if (!b) return { pack: null, outbox: [] };
  const d = JSON.parse(await open_(c.key, b)) as OfflineData;
  return { ...d, outbox: d.outbox ?? [] };
}

type Locked = { meta: Meta; data: Blob_ };
async function lockedKeys(login: string): Promise<string[]> {
  const d = await db();
  const prefix = `locked:${norm(login)}:`;
  return new Promise((ok, fail) => {
    const r = d.transaction(STORE).objectStore(STORE).getAllKeys(IDBKeyRange.bound(prefix, `${prefix}\uffff`));
    r.onsuccess = () => ok(r.result.map(String));
    r.onerror = () => fail(r.error);
  });
}

/** Offline work kept from before a password change (still locked with the old password). */
export async function lockedCount(login: string | null | undefined): Promise<number> {
  if (!login) return 0;
  return (await lockedKeys(login).catch(() => [])).length;
}

/** Open work kept from before a password change with the old password, and put its unsent items
 *  back in the outbox. Returns how many items came back, or null when the password does not open it. */
export async function unlockOld(login: string, oldPassword: string): Promise<number | null> {
  let back = 0;
  let opened = false;
  for (const k of await lockedKeys(login)) {
    const v = await get<Locked>(k);
    if (!v) continue;
    try {
      const key = await derive(oldPassword, new Uint8Array(v.meta.salt));
      const old = JSON.parse(await open_(key, v.data)) as OfflineData;
      opened = true;
      const items = old.outbox ?? [];
      // Photos come back sealed with the key in use now (they are kept until then).
      for (const it of items) if (isPhoto(it)) await resealPhoto(it.id, key).catch(() => undefined);
      await update((d) => items.reduce((acc, it) => (acc.outbox.some((x) => x.id === it.id) ? acc : withItem(acc, it) as OfflineData), d));
      back += items.length;
      await del(k);
    } catch {
      // Not this password, or not this copy: it stays.
    }
  }
  return opened ? back : null;
}

/** Save the copy. In the same transaction: new photo bytes (`extra`), and the bytes of photos that
 *  just left the outbox (sent, or removed by the person) are deleted, so the two never disagree. */
async function save(d: OfflineData, before: OfflineData, extra: Op[] = []) {
  const c = await current();
  if (!c) throw new Error("Offline work is locked. Sign in again.");
  const keep = new Set(d.outbox.filter(isPhoto).map((x) => x.id));
  const gone: Op[] = before.outbox.filter((x) => isPhoto(x) && !keep.has(x.id)).map((x) => ({ key: photoKey(c.login, x.id), del: true }));
  const refused = d.outbox.filter((x) => x.error).length;
  await writeAll([
    { key: `data:${c.login}`, value: await seal(c.key, JSON.stringify(d)) },
    { key: `pending:${c.login}`, value: { waiting: d.outbox.length - refused, refused } satisfies Pending },
    ...extra,
    ...gone,
  ]);
}

// One change at a time, so two quick saves never lose each other.
let chain: Promise<unknown> = Promise.resolve();
export function update(f: (d: OfflineData) => OfflineData, extra?: (d: OfflineData, login: string, key: CryptoKey) => Promise<Op[]>): Promise<OfflineData> {
  const next = chain.then(async () => {
    const before = await loadStrict();
    const d = f(before);
    const c = await current();
    await save(d, before, extra && c ? await extra(d, c.login, c.key) : []);
    return d;
  });
  chain = next.catch(() => undefined);
  return next;
}

export const setPack = (pack: Pack) => update((d) => ({ ...d, pack }));
export const setCatalogue = (catalogue: CataloguePack) => update((d) => ({ ...d, catalogue }));
export const setSalesPack = (sales: SalesPack) => update((d) => ({ ...d, sales }));
/** A fresh visits pack; the phone's own visits the server now has (older days) are forgotten. */
export const setVisitsPack = (visits: VisitsPack) => update((d) => ({ ...d, visits, ...prunedVisits(d, visits) }));
/** Save a check-in (with its one location reading) on the phone and in the outbox. */
export const saveCheckIn = (c: CheckIn, now = Date.now()) => update((d) => withCheckIn(d, c, now) as OfflineData);
/** Save an outcome change; it is sent after the visit's check-in, with the version the server gives. */
export const saveOutcome = (v: LocalVisit, change: OutcomeChange, knownVersion: number | null, now = Date.now()) =>
  update((d) => withOutcomeChange(d, v, change, { id: crypto.randomUUID(), now, knownVersion }) as OfflineData);
/** Remove a refused visit item and the changes that follow it (the person confirmed). */
export const removeVisitItems = (id: string) => update((d) => withoutVisitItems(d, id) as OfflineData);

// Product photos (small ones), each sealed on its own so the catalogue stays quick to open.
type SealedBytes = { iv: number[]; data: ArrayBuffer };
export async function hasThumb(id: string): Promise<boolean> {
  const c = await current();
  return !!c && !!(await get(`thumb:${c.login}:${id}`).catch(() => undefined));
}
export async function putThumb(id: string, blob: Blob): Promise<void> {
  const c = await current();
  if (!c) return;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, c.key, await blob.arrayBuffer());
  await put(`thumb:${c.login}:${id}`, { iv: [...iv], data } satisfies SealedBytes);
}
export async function getThumb(id: string): Promise<Blob | null> {
  const c = await current();
  if (!c) return null;
  const b = await get<SealedBytes>(`thumb:${c.login}:${id}`).catch(() => undefined);
  if (!b) return null;
  try {
    const out = await crypto.subtle.decrypt({ name: "AES-GCM", iv: new Uint8Array(b.iv) }, c.key, b.data);
    const head = new Uint8Array(out.slice(0, 12));
    const type = head[0] === 0x89 ? "image/png" : head[8] === 0x57 && head[9] === 0x45 ? "image/webp" : "image/jpeg";
    return new Blob([out], { type });
  } catch {
    return null;
  }
}

/** The price a party pays offline, in the same order as the server: its own price, then its
 *  lists (own, group, default). With no party, the default list. */
export function offlinePrice(cat: CataloguePack, productId: string, partyId: string | null): (CatPrice & { from: string }) | null {
  const lists = cat.lists ?? [];
  const party = partyId ? cat.parties?.find((p) => p.id === partyId) : undefined;
  const own = party?.own_prices[productId];
  if (own) return { ...own, from: "Their own price" };
  const order = party ? party.lists : lists.filter((l) => l.is_default).map((l) => l.id);
  for (const id of order) {
    const l = lists.find((x) => x.id === id);
    const p = l?.prices[productId];
    if (l && p) return { ...p, from: l.name };
  }
  return null;
}
export const addToOutbox = (item: OutboxItem) => update((d) => withItem(d, item) as OfflineData);
/** Remove an item and what waits on it (its photos), which the person confirmed. */
export const removeFromOutbox = (id: string) => update((d) => withoutItemAndFollowers(d, id) as OfflineData);
/** A refused sales document fixed under a new ID: its photos follow it. */
export const replaceSalesDoc = (oldId: string, item: OutboxItem) => update((d) => withReplacedDoc(d, oldId, item) as OfflineData);

// Offline photos: each sealed on its own (not inside the copy), saved in the same transaction as
// its outbox item, deleted in the same transaction as the item leaves.
const photoKey = (login: string, id: string) => `photo:${login}:${id}`;

/** Save a photo (already shrunk and re-encoded) and its outbox item together. Throws, saving
 *  nothing, when it does not fit (the message says so plainly). */
export function savePhoto(item: OutboxItem, bytes: Blob): Promise<OfflineData> {
  return update(
    (d) => withPhoto(d, item) as OfflineData,
    async (d, login, key) => {
      if (!d.outbox.some((x) => x.id === item.id)) return [];
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, await bytes.arrayBuffer());
      return [{ key: photoKey(login, item.id), value: { iv: [...iv], data } satisfies SealedBytes }];
    },
  );
}

/** Save a supplier bill scanned with no signal: the bill, its pages (bytes sealed one by one) and
 *  the "read it" step, all in one transaction. Throws, saving nothing, when a page does not fit. */
export function savePurchaseScan(items: OutboxItem[], pages: Record<string, Blob>): Promise<OfflineData> {
  return update(
    (d) => withPurchaseScan(d, items) as OfflineData,
    async (d, login, key) => {
      const ops: Op[] = [];
      for (const it of items) {
        const bytes = pages[it.id];
        if (it.type !== "photo" || !bytes || !d.outbox.some((x) => x.id === it.id)) continue;
        const iv = crypto.getRandomValues(new Uint8Array(12));
        const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, await bytes.arrayBuffer());
        ops.push({ key: photoKey(login, it.id), value: { iv: [...iv], data } satisfies SealedBytes });
      }
      return ops;
    },
  );
}

/** Where a person with purchases.create scans bills offline (set while online). */
export const setPurchaseScan = (purchase_scan: PurchaseScanPlace | null) => update((d) => ({ ...d, purchase_scan }));

/** A photo's bytes, or null when they are not on this phone or cannot be opened. */
export async function getPhoto(id: string): Promise<Blob | null> {
  const c = await current();
  if (!c) return null;
  const b = await get<SealedBytes>(photoKey(c.login, id)).catch(() => undefined);
  if (!b) return null;
  try {
    return new Blob([await crypto.subtle.decrypt({ name: "AES-GCM", iv: new Uint8Array(b.iv) }, c.key, b.data)], { type: PHOTO_MIME });
  } catch {
    return null;
  }
}

/** A photo kept from before a password change: open it with the old key, seal it with today's. */
async function resealPhoto(id: string, oldKey: CryptoKey): Promise<void> {
  const c = await current();
  if (!c) return;
  const k = photoKey(c.login, id);
  const b = await get<SealedBytes>(k);
  if (!b) return;
  let plain: ArrayBuffer;
  try {
    plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: new Uint8Array(b.iv) }, oldKey, b.data);
  } catch {
    return; // Already sealed with today's key (an earlier try got this far), or not this copy.
  }
  const iv = crypto.getRandomValues(new Uint8Array(12));
  await put(k, { iv: [...iv], data: await crypto.subtle.encrypt({ name: "AES-GCM", iv }, c.key, plain) } satisfies SealedBytes);
}

/** Send what was written offline, oldest first, for the businesses this person can open (see
 *  outbox.ts for the rules). `force` skips the wait after a failed try ("Send now"). Photos go
 *  only when `upload` is given (the file as the raw body); otherwise they wait. */
export function flush(api: Api, workspaces: string[] | null, force = false, upload?: Upload): Promise<FlushResult> {
  return flushOutbox({ read: loadStrict, update: (f) => update((d) => f(d) as OfflineData) }, api, { workspaces, force, upload, photo: upload ? getPhoto : undefined });
}

// The phone's outbox: what was written with no signal, kept (encrypted, see store.ts) until the
// server has it. Kept free of IndexedDB and React so the sending rules can be tested.
//
// The rules:
// - Every item carries an ID made on the phone. The server keeps one entry per ID, so sending an
//   item again (the answer was lost, two tabs sent it) never makes a second entry.
// - Items go oldest first. A network failure, a server error (5xx), a lost sign-in (401) or "too
//   many requests" (429) stops the run; the item stays and is tried again later, waiting longer
//   after each failure (5 s, 10 s, 20 s ... up to 15 minutes).
// - Anything else the server refuses (4xx) stays on the phone with the server's reason, and the
//   rest carry on. Only the person can fix or remove a refused item.
// - An item leaves the outbox only when the server has accepted it, or when the person removes
//   it. Nothing is ever dropped by itself.
// - Some items follow another (a visit's later outcome change follows its check-in). Such an item
//   is sent only after the one it follows has reached the server, and takes the visit's version
//   from that answer. While the one it follows is refused, it waits with it.
// - A visit change the server calls a conflict (409) is checked against the visit as the server
//   has it now: if the server already has exactly this change (the answer to an earlier send was
//   lost), it counts as sent. Otherwise it stays, refused, until the person decides.
// - A photo (photos.ts) goes as the file itself (a raw body, not JSON), after the order, return
//   request or visit it belongs to has reached the server. If the server cannot find that thing
//   (404) while it still waits in the outbox, the photo keeps waiting: it is not refused.
// - A supplier bill scanned with no signal (Purchases) goes in three steps, all with IDs made on
//   the phone: the bill itself, then each page (a photo item, in page order), then "read it". The
//   read step goes only once no page of that bill waits on the phone; while a page is refused it
//   waits with it, so a bill is never read with a page missing unless the person removes it.

export type OutboxType = "receipt" | "follow_up" | "sales_doc" | "visit" | "visit_change" | "photo" | "purchase_bill" | "purchase_read";

import { isPhoto, photoBody, photoHeaders, photoPath, PHOTO_MIME, PHOTO_TIMEOUT_MS, targetStillWaiting } from "./photos";

export type OutboxItem = {
  id: string;
  type: OutboxType;
  /** The business the item is sent through (its path); for a sales document, the company it was made in. */
  workspace_id: string;
  party: { id: string; name: string };
  body: Record<string, unknown>;
  created_at: number;
  /** Why the server refused it (it stays until someone fixes or removes it). */
  error?: string;
  /** The server's error code with the refusal (e.g. "conflict" when the ID is already used). */
  error_code?: string;
  /** Failed tries that may succeed later (no signal, server busy), and when to try next. */
  attempts?: number;
  next_at?: number;
  last_problem?: string;
  /** Sales documents: the kind, a short summary, and the offline form as it was, to fix it later. */
  kind?: "order" | "return";
  summary?: string;
  draft?: unknown;
  /** The ID of the outbox item that must reach the server before this one. */
  after?: string;
  /** Visit changes: the visit (its phone-made ID) that is changed. */
  visit_id?: string;
  /** Visit changes: the person chose to send theirs over the server's latest (after a conflict). */
  rebase?: boolean;
};

/** What the server answered for an item it accepted (kept for a while so the person sees the number). */
export type SentItem = { id: string; type: OutboxType; kind?: string; label: string | null; status: string | null; party: string; at: number };

export type OutboxData = {
  outbox: OutboxItem[]; sent?: SentItem[];
  /** The latest version the server gave for each visit made or changed on this phone. */
  visit_versions?: Record<string, number>;
};

export const MAX_SENT_KEPT = 30;
export const BACKOFF_FIRST_MS = 5_000;
export const BACKOFF_MAX_MS = 15 * 60_000;
export const REQUEST_TIMEOUT_MS = 60_000;

/** Where an item is sent. */
export function pathFor(it: Pick<OutboxItem, "type" | "workspace_id"> & { visit_id?: string }): string {
  const ws = `/w/${it.workspace_id}`;
  if (it.type === "receipt") return `${ws}/money/entries`;
  if (it.type === "follow_up") return `${ws}/follow-ups`;
  if (it.type === "visit") return `${ws}/visits`;
  if (it.type === "visit_change") return `${ws}/visits/${encodeURIComponent(it.visit_id ?? "")}`;
  if (it.type === "photo") return `${ws}/attachments`;
  if (it.type === "purchase_bill") return `${ws}/purchases/bills`;
  if (it.type === "purchase_read") return `${purchaseBillPath(it)}/read`;
  return `${ws}/sales/docs`;
}

/** The supplier bill a "read it" item is for, as a path (GET it to see whether reading started). */
export function purchaseBillPath(it: Pick<OutboxItem, "workspace_id"> & { body?: Record<string, unknown> }): string {
  return `/w/${it.workspace_id}/purchases/bills/${encodeURIComponent(billOfRead(it))}`;
}

/** The bill a "read it" item is for. */
export function billOfRead(it: { body?: Record<string, unknown> }): string {
  return String(it.body?.bill_id ?? "");
}

/** The pages of a supplier bill that still wait on the phone (sent pages have left the outbox). */
export function pagesWaiting(items: OutboxItem[], billId: string): OutboxItem[] {
  return items.filter((x) => isPhoto(x) && photoBody(x).target_kind === "purchase_bill" && photoBody(x).target_id === billId);
}

/** How an item is sent: a visit change changes the visit (PATCH); everything else is new. */
export function methodFor(it: Pick<OutboxItem, "type">): "POST" | "PATCH" {
  return it.type === "visit_change" ? "PATCH" : "POST";
}

/** The visit an item belongs to (a check-in is its own visit). */
export function visitOf(it: Pick<OutboxItem, "type" | "id" | "visit_id">): string | null {
  if (it.type === "visit") return it.id;
  if (it.type === "visit_change") return it.visit_id ?? null;
  return null;
}

/** Items that cannot go yet because one they follow was refused (or follows a refused one). */
export function waitingOnRefused(items: OutboxItem[]): Set<string> {
  const byId = new Map(items.map((x) => [x.id, x]));
  const out = new Set<string>();
  for (const it of items) {
    // "Read the bill" waits while one of its pages is refused (or waits on a refused item).
    if (it.type === "purchase_read" && pagesWaiting(items, billOfRead(it)).some((p) => p.error)) {
      out.add(it.id);
      continue;
    }
    const seen = new Set<string>([it.id]);
    let p = it.after ? byId.get(it.after) : undefined;
    while (p) {
      if (p.error || seen.has(p.id)) {
        out.add(it.id);
        break;
      }
      seen.add(p.id);
      p = p.after ? byId.get(p.after) : undefined;
    }
  }
  return out;
}

/** The item and every item that follows it, however far down. */
export function followers(items: OutboxItem[], id: string): string[] {
  const out = [id];
  for (let i = 0; i < out.length; i++) for (const x of items) if (x.after === out[i] && !out.includes(x.id)) out.push(x.id);
  return out;
}

/** Oldest first; same moment: by ID, so the order never changes between runs. */
export function ordered<T extends Pick<OutboxItem, "created_at" | "id">>(items: T[]): T[] {
  return [...items].sort((a, b) => a.created_at - b.created_at || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** How long to wait after this many failed tries in a row. */
export function backoffMs(attempts: number): number {
  if (attempts <= 0) return 0;
  return Math.min(BACKOFF_MAX_MS, BACKOFF_FIRST_MS * 2 ** Math.min(attempts - 1, 20));
}

export type ApiError = { code?: string; message?: string; status?: number };

/** A photo whose bytes the phone could not read back: kept, refused, for the person to see. */
export const PHOTO_UNREADABLE = "photo_unreadable";

/** Will trying again later help ("retry"), or did the server refuse the item itself ("refused")? */
export function classify(e: unknown): "retry" | "refused" {
  const err = (e ?? {}) as ApiError;
  const s = err.status;
  if (err.code === "network" || err.code === "timeout" || !s) return "retry";
  if (s >= 500 || s === 401 || s === 408 || s === 425 || s === 429) return "retry";
  return "refused";
}

/** The words kept with a refused item: the server's own message (e.g. "Lakshmi Stores is archived
 *  in Vahikosha…"), never a bare "not found". */
export function refusalText(e: unknown, type?: OutboxType): string {
  const err = (e ?? {}) as ApiError;
  const msg = (err.message ?? "").trim();
  const bare = !msg || /^(not found|forbidden|conflict|bad request|error)$/i.test(msg);
  if (!bare) return msg;
  if (type === "photo") {
    if (err.status === 404) return "Vahikosha could not find the order, return request or visit this photo belongs to for you. It may have been removed, cancelled or given to someone else.";
    if (err.status === 403) return "Your role cannot add photos to this any more. Ask your Owner.";
    if (err.status === 409) return "Vahikosha already has a different file with this photo's ID. Remove this photo and take it again.";
    if (err.status === 413) return "This photo is too large for Vahikosha. Remove it and take it again.";
  }
  if (type === "purchase_bill" || type === "purchase_read") {
    if (err.status === 404) return "Vahikosha could not find this supplier bill for you. It may have been discarded.";
    if (err.status === 403) return "Your role cannot scan supplier bills in this company any more. Ask your Owner.";
    if (err.status === 409) return "Vahikosha already has a different bill with this ID. Remove this one and scan the bill again.";
  }
  if (type === "visit_change" && err.status === 403) return "Your own visit's outcome can be changed only on the day of the visit (a manager can change it up to 3 days later from a phone). Ask your manager.";
  if ((type === "visit" || type === "visit_change") && err.status === 404) return "Vahikosha could not find this party or visit for you. The party may have been given to someone else, or archived.";
  if (err.status === 404) return "Vahikosha could not find the party or a product for you. It may have been given to someone else, or removed.";
  if (err.status === 403) return "Your role cannot do this in that company any more. Ask your Owner.";
  if (err.status === 409) return "Vahikosha already has something with this ID. Check Sales & Orders before sending it again.";
  return msg || "Vahikosha did not accept it";
}

/** Add an item, or replace the one with the same ID (a fixed item keeps its place: its time). */
export function withItem(d: OutboxData, item: OutboxItem): OutboxData {
  const others = d.outbox.filter((x) => x.id !== item.id);
  return { ...d, outbox: [...others, item] };
}

export function withoutItem(d: OutboxData, id: string): OutboxData {
  return { ...d, outbox: d.outbox.filter((x) => x.id !== id) };
}

/** Remove an item and every item that follows it (the person confirmed all of them). */
export function withoutItemAndFollowers(d: OutboxData, id: string): OutboxData {
  const gone = new Set(followers(d.outbox, id));
  return { ...d, outbox: d.outbox.filter((x) => !gone.has(x.id)) };
}

/** The day in India (YYYY-MM-DD) at this moment: India keeps UTC+5:30 all year. */
export function indiaDate(ms: number): string {
  return new Date(ms + 330 * 60_000).toISOString().slice(0, 10);
}

/** The request body: what was written, with its phone-made ID and the offline mark. A sales
 *  document also says the day it was written on the phone (`written_at`), so the server can tell
 *  a late arrival from a date picked by hand; items saved before this existed get it from their
 *  saved time. */
export function requestBody(it: OutboxItem): Record<string, unknown> {
  // A visit change goes to the visit's own address; its outbox ID is the phone's, not the visit's.
  const out: Record<string, unknown> = it.type === "visit_change" ? { ...it.body, offline: true } : { ...it.body, id: it.id, offline: true };
  if ((it.type === "sales_doc" || it.type === "visit" || it.type === "visit_change" || it.type === "purchase_bill") && typeof out.written_at !== "string") out.written_at = indiaDate(it.created_at);
  return out;
}

/** Items that may be sent now, oldest first: not refused, for a business this person can open.
 *  While the oldest is waiting out a back-off nothing is sent, so the order is kept; `force`
 *  ("Send now") skips the wait. */
export function due(items: OutboxItem[], now: number, workspaces: string[] | null, force = false): OutboxItem[] {
  const blocked = waitingOnRefused(items);
  const list = ordered(items).filter((x) => !x.error && !blocked.has(x.id) && (!workspaces || workspaces.includes(x.workspace_id)));
  if (!force && list.length && (list[0]!.next_at ?? 0) > now) return [];
  return list;
}

export type Store = {
  read(): Promise<OutboxData>;
  update(f: (d: OutboxData) => OutboxData): Promise<unknown>;
};
export type Api = (method: "POST" | "PATCH" | "GET", path: string, body?: unknown) => Promise<unknown>;
/** POST with the file itself as the body (photos), not JSON. */
export type Upload = (path: string, body: Blob, contentType: string, headers?: Record<string, string>) => Promise<unknown>;
/** The encrypted store's photo bytes, by the photo item's ID (null when they cannot be read). */
export type PhotoReader = (id: string) => Promise<Blob | null>;
export type FlushResult = {
  sent: number; refused: number; waiting: number; stopped: boolean; sentItems: SentItem[];
  /** Photos the server could not file yet because their thing still waits in the outbox. */
  held: number;
};

function withTimeout<T>(p: Promise<T>, ms: number): Promise<T> {
  if (!ms) return p;
  return new Promise<T>((ok, fail) => {
    const t = setTimeout(() => fail({ code: "timeout", message: "Vahikosha took too long to answer." }), ms);
    p.then((v) => (clearTimeout(t), ok(v)), (e) => (clearTimeout(t), fail(e)));
  });
}

function sentRecord(it: OutboxItem, answer: unknown, now: number): SentItem {
  const a = (answer ?? {}) as { label?: unknown; number?: unknown; status?: unknown };
  const label = typeof a.label === "string" ? a.label : typeof a.number === "string" ? a.number : null;
  return { id: it.id, type: it.type, kind: it.kind, label, status: typeof a.status === "string" ? a.status : null, party: it.party.name, at: now };
}

export type FlushOptions = {
  workspaces?: string[] | null; now?: () => number; timeoutMs?: number; force?: boolean;
  /** Photos are sent only when both are given; without them they wait (never dropped). */
  upload?: Upload; photo?: PhotoReader;
  photoTimeoutMs?: number;
};

let running: Promise<FlushResult> | null = null;

/** Send what is due, oldest first. One run at a time: a second call while one runs gets the
 *  same result. */
export function flushOutbox(store: Store, api: Api, opts: FlushOptions = {}): Promise<FlushResult> {
  if (running) return running;
  running = run(store, api, opts).finally(() => {
    running = null;
  });
  return running;
}

/** A visit's version in the server's answer, if it gave one. */
function versionIn(answer: unknown): number | null {
  const v = (answer ?? {}) as { version?: unknown };
  return typeof v.version === "number" && Number.isFinite(v.version) ? v.version : null;
}

const CHANGE_FIELDS = ["outcome", "note", "next_visit_on", "checked_out_at"] as const;

/** Does the visit, as the server has it now, already carry everything this change sets? */
export function alreadyApplied(it: OutboxItem, server: unknown): boolean {
  const v = (server ?? {}) as Record<string, unknown>;
  if (v.status !== undefined && v.status !== "ok") return false;
  const norm = (x: unknown) => (x === undefined || x === "" ? null : typeof x === "string" ? x.trim() || null : x);
  return CHANGE_FIELDS.every((k) => !(k in it.body) || norm(it.body[k]) === norm(v[k]));
}

type Attempt = { ok: true; answer: unknown } | { ok: false; err: unknown };

/** Send one item. A visit change the person chose to send over the latest first reads the latest
 *  version; a visit change refused as a conflict is checked against the server's copy. */
async function attempt(api: Api, it: OutboxItem, timeoutMs: number, opts: FlushOptions): Promise<Attempt> {
  const call = (m: "POST" | "PATCH" | "GET", p: string, b?: unknown) => withTimeout(api(m, p, b), timeoutMs);
  if (it.type === "photo") {
    try {
      const blob = await opts.photo!(it.id);
      if (!blob) return { ok: false, err: { status: 0, code: PHOTO_UNREADABLE, message: "The photo could not be read on this phone. Remove it and take it again." } };
      const b = photoBody(it);
      return { ok: true, answer: await withTimeout(opts.upload!(photoPath(it), blob, b.mime || PHOTO_MIME, photoHeaders(it)), opts.photoTimeoutMs ?? PHOTO_TIMEOUT_MS) };
    } catch (e) {
      return { ok: false, err: e };
    }
  }
  if (it.type === "purchase_read") {
    // Reading costs money: when the server has already started reading this bill (an earlier
    // send whose answer was lost, or someone pressed Read), that counts as sent.
    try {
      const bill = (await call("GET", purchaseBillPath(it))) as { read?: { started_at?: unknown } } | null;
      if (bill?.read?.started_at) return { ok: true, answer: bill };
      return { ok: true, answer: await call("POST", pathFor(it), {}) };
    } catch (e) {
      return { ok: false, err: e };
    }
  }
  try {
    let body = requestBody(it);
    if (it.type === "visit_change" && it.rebase) {
      const latest = versionIn(await call("GET", pathFor(it)));
      if (latest != null) body = { ...body, version: latest };
    }
    return { ok: true, answer: await call(methodFor(it), pathFor(it), body) };
  } catch (e) {
    const err = (e ?? {}) as ApiError;
    if (it.type !== "visit_change" || err.status !== 409) return { ok: false, err: e };
    try {
      const cur = await call("GET", pathFor(it));
      return alreadyApplied(it, cur) ? { ok: true, answer: cur } : { ok: false, err: e };
    } catch (e2) {
      // Could not look: try the whole thing again later rather than call it refused.
      return { ok: false, err: classify(e2) === "retry" ? e2 : e };
    }
  }
}

/** After an item reached the server: it leaves the outbox; a sales document is kept in "sent";
 *  for a visit, the items that follow it take the version the server just gave. */
export function afterSent(d: OutboxData, it: OutboxItem, answer: unknown, rec: SentItem): OutboxData {
  let next = withoutItem(d, it.id);
  if (it.type === "sales_doc") next = { ...next, sent: [rec, ...(d.sent ?? []).filter((x) => x.id !== it.id)].slice(0, MAX_SENT_KEPT) };
  const visit = visitOf(it);
  const version = versionIn(answer);
  if (visit && version != null) {
    next = {
      ...next,
      outbox: next.outbox.map((x) => (x.after === it.id && x.type === "visit_change" ? { ...x, after: undefined, body: { ...x.body, version } } : x)),
      visit_versions: { ...(d.visit_versions ?? {}), [visit]: Math.max(version, d.visit_versions?.[visit] ?? 0) },
    };
  }
  return next;
}

async function run(store: Store, api: Api, opts: FlushOptions): Promise<FlushResult> {
  const now = opts.now ?? Date.now;
  const timeoutMs = opts.timeoutMs ?? REQUEST_TIMEOUT_MS;
  const out: FlushResult = { sent: 0, refused: 0, waiting: 0, stopped: false, sentItems: [], held: 0 };
  const { outbox } = await store.read();
  for (const planned of due(outbox, now(), opts.workspaces ?? null, opts.force)) {
    // Read it again: an earlier item may have given it its version, or the person removed it.
    const fresh = await store.read();
    const it = fresh.outbox.find((x) => x.id === planned.id);
    if (!it || it.error) continue;
    // The item it follows has not reached the server (refused in this run, or still waiting).
    if (it.after && fresh.outbox.some((x) => x.id === it.after)) continue;
    // A photo needs the raw-body sender; without one it waits (it is never dropped).
    if (it.type === "photo" && (!opts.upload || !opts.photo)) continue;
    // A bill is read only once all its pages have reached the server.
    if (it.type === "purchase_read" && pagesWaiting(fresh.outbox, billOfRead(it)).length) continue;
    const r = await attempt(api, it, timeoutMs, opts);
    if (r.ok) {
      const rec = sentRecord(it, r.answer, now());
      await store.update((d) => afterSent(d, it, r.answer, rec));
      out.sent++;
      out.sentItems.push(rec);
      continue;
    }
    const err = (r.err ?? {}) as ApiError;
    // The photo's order, return request or visit has not reached the server yet: keep waiting.
    if (it.type === "photo" && err.status === 404) {
      const cur = await store.read();
      if (targetStillWaiting(cur.outbox, it)) {
        await store.update((d) => ({
          ...d,
          outbox: d.outbox.map((x) => (x.id === it.id ? { ...x, last_problem: "Waits for the order, return request, visit or bill it belongs to to reach Vahikosha.", after: photoBody(x).target_id } : x)),
        }));
        out.held++;
        continue;
      }
    }
    if (err.code === PHOTO_UNREADABLE) {
      out.refused++;
      await store.update((d) => ({ ...d, outbox: d.outbox.map((x) => (x.id === it.id ? { ...x, error: err.message, error_code: err.code, next_at: undefined } : x)) }));
      continue;
    }
    if (classify(r.err) === "retry") {
      const t = now();
      await store.update((d) => ({
        ...d,
        outbox: d.outbox.map((x) => {
          if (x.id !== it.id) return x;
          const attempts = (x.attempts ?? 0) + 1;
          return { ...x, attempts, next_at: t + backoffMs(attempts), last_problem: err.message ?? "Not sent yet" };
        }),
      }));
      out.stopped = true;
      break;
    }
    out.refused++;
    await store.update((d) => ({
      ...d,
      outbox: d.outbox.map((x) => (x.id === it.id ? { ...x, error: refusalText(err, it.type), error_code: err.code, next_at: undefined } : x)),
    }));
  }
  const after = await store.read();
  out.waiting = after.outbox.filter((x) => !x.error).length;
  return out;
}

/** Ready to send again after the person fixed it: the refusal and the back-off are cleared. */
export function cleared(it: OutboxItem): OutboxItem {
  const { error: _e, error_code: _c, attempts: _a, next_at: _n, last_problem: _l, ...rest } = it;
  return rest;
}

/** A refused visit change the person chose to send anyway: it is sent over the visit as the
 *  server has it at that moment (the server's latest version is read just before). */
export function sendMineAnyway(it: OutboxItem): OutboxItem {
  return { ...cleared(it), rebase: true };
}

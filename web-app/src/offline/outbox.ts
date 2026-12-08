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

export type OutboxType = "receipt" | "follow_up" | "sales_doc";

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
};

/** What the server answered for an item it accepted (kept for a while so the person sees the number). */
export type SentItem = { id: string; type: OutboxType; kind?: string; label: string | null; status: string | null; party: string; at: number };

export type OutboxData = { outbox: OutboxItem[]; sent?: SentItem[] };

export const MAX_SENT_KEPT = 30;
export const BACKOFF_FIRST_MS = 5_000;
export const BACKOFF_MAX_MS = 15 * 60_000;
export const REQUEST_TIMEOUT_MS = 60_000;

/** Where an item is sent. */
export function pathFor(it: Pick<OutboxItem, "type" | "workspace_id">): string {
  const ws = `/w/${it.workspace_id}`;
  if (it.type === "receipt") return `${ws}/money/entries`;
  if (it.type === "follow_up") return `${ws}/follow-ups`;
  return `${ws}/sales/docs`;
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
export function refusalText(e: unknown): string {
  const err = (e ?? {}) as ApiError;
  const msg = (err.message ?? "").trim();
  const bare = !msg || /^(not found|forbidden|conflict|bad request|error)$/i.test(msg);
  if (!bare) return msg;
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

/** The day in India (YYYY-MM-DD) at this moment: India keeps UTC+5:30 all year. */
export function indiaDate(ms: number): string {
  return new Date(ms + 330 * 60_000).toISOString().slice(0, 10);
}

/** The request body: what was written, with its phone-made ID and the offline mark. A sales
 *  document also says the day it was written on the phone (`written_at`), so the server can tell
 *  a late arrival from a date picked by hand; items saved before this existed get it from their
 *  saved time. */
export function requestBody(it: OutboxItem): Record<string, unknown> {
  const out: Record<string, unknown> = { ...it.body, id: it.id, offline: true };
  if (it.type === "sales_doc" && typeof out.written_at !== "string") out.written_at = indiaDate(it.created_at);
  return out;
}

/** Items that may be sent now, oldest first: not refused, for a business this person can open.
 *  While the oldest is waiting out a back-off nothing is sent, so the order is kept; `force`
 *  ("Send now") skips the wait. */
export function due(items: OutboxItem[], now: number, workspaces: string[] | null, force = false): OutboxItem[] {
  const list = ordered(items).filter((x) => !x.error && (!workspaces || workspaces.includes(x.workspace_id)));
  if (!force && list.length && (list[0]!.next_at ?? 0) > now) return [];
  return list;
}

export type Store = {
  read(): Promise<OutboxData>;
  update(f: (d: OutboxData) => OutboxData): Promise<unknown>;
};
export type Api = (method: "POST", path: string, body: unknown) => Promise<unknown>;
export type FlushResult = { sent: number; refused: number; waiting: number; stopped: boolean; sentItems: SentItem[] };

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

export type FlushOptions = { workspaces?: string[] | null; now?: () => number; timeoutMs?: number; force?: boolean };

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

async function run(store: Store, api: Api, opts: FlushOptions): Promise<FlushResult> {
  const now = opts.now ?? Date.now;
  const timeoutMs = opts.timeoutMs ?? REQUEST_TIMEOUT_MS;
  const out: FlushResult = { sent: 0, refused: 0, waiting: 0, stopped: false, sentItems: [] };
  const { outbox } = await store.read();
  for (const it of due(outbox, now(), opts.workspaces ?? null, opts.force)) {
    try {
      const answer = await withTimeout(api("POST", pathFor(it), requestBody(it)), timeoutMs);
      const rec = sentRecord(it, answer, now());
      await store.update((d) => {
        const next = withoutItem(d, it.id);
        return it.type === "sales_doc" ? { ...next, sent: [rec, ...(d.sent ?? []).filter((x) => x.id !== it.id)].slice(0, MAX_SENT_KEPT) } : next;
      });
      out.sent++;
      out.sentItems.push(rec);
    } catch (e) {
      const err = (e ?? {}) as ApiError;
      if (classify(e) === "retry") {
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
        outbox: d.outbox.map((x) => (x.id === it.id ? { ...x, error: refusalText(err), error_code: err.code, next_at: undefined } : x)),
      }));
    }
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

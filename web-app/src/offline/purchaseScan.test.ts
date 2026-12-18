import { describe, expect, it } from "vitest";
import { due, flushOutbox, pathFor, requestBody, waitingOnRefused, withoutItem, withoutItemAndFollowers, type OutboxData } from "./outbox";
import { photoBody, photoPath, PHOTO_MAX_BYTES, PHOTOS_TOTAL_MAX_BYTES, targetStillWaiting } from "./photos";
import { purchaseScanItems, purchasesWaiting, readItemId, withPurchaseScan } from "./purchaseScan";

const T0 = Date.UTC(2026, 11, 18, 5, 0); // 18 Dec 2026, 10:30 in India
const co = { id: "ws1", name: "Sharma Traders" };
const pages = (n: number, size = 1000) => Array.from({ length: n }, (_, i) => ({ id: `page-${i + 1}-abcdef`, file_name: `bill-${i + 1}.jpg`, size, width: 1200, height: 1600 }));

function memStore(init: OutboxData) {
  let d: OutboxData = structuredClone(init);
  return {
    read: async () => structuredClone(d),
    update: async (f: (x: OutboxData) => OutboxData) => {
      d = f(structuredClone(d));
    },
    get: () => d,
  };
}

/** A stand-in server: bills idempotent on their ID, pages idempotent on theirs (only for a bill it
 *  has), and reading that starts once. */
function fakeServer() {
  const bills = new Map<string, { pages: string[]; reads: number }>();
  const calls: string[] = [];
  const api = async (m: string, p: string, b?: unknown) => {
    const read = /\/purchases\/bills\/([^/]+)\/read$/.exec(p);
    const one = /\/purchases\/bills\/([^/]+)$/.exec(p);
    if (m === "POST" && p.endsWith("/purchases/bills")) {
      const id = (b as { id: string }).id;
      calls.push(`bill#${id}`);
      if (!bills.has(id)) bills.set(id, { pages: [], reads: 0 });
      return { id, status: "to_check", version: 1 };
    }
    if (m === "GET" && one) {
      calls.push(`get#${one[1]}`);
      const x = bills.get(one[1]!);
      if (!x) throw { status: 404, code: "not_found", message: "Not found" };
      return { id: one[1], read: { started_at: x.reads ? T0 : null } };
    }
    if (m === "POST" && read) {
      calls.push(`read#${read[1]}`);
      const x = bills.get(read[1]!)!;
      if (!x.pages.length) throw { status: 400, code: "bad_request", message: "Add a photo or PDF of the bill first." };
      x.reads++;
      return { id: read[1], status: "reading" };
    }
    throw new Error(`unexpected ${m} ${p}`);
  };
  const upload = async (p: string) => {
    const u = new URL(p, "http://x");
    const id = u.searchParams.get("id")!;
    const target = u.searchParams.get("target_id")!;
    calls.push(`page#${id}`);
    const x = bills.get(target);
    if (!x) throw { status: 404, code: "not_found", message: "Not found" };
    if (!x.pages.includes(id)) x.pages.push(id);
    return { id, status: "active" };
  };
  return { bills, calls, api, upload };
}
const photo = async () => new Blob([new Uint8Array([0xff, 0xd8, 0xff])], { type: "image/jpeg" });
const net = { code: "network", message: "Cannot reach Vahikosha." };

describe("a supplier bill scanned with no signal", () => {
  it("is kept as the bill, its pages in order, then 'read it'", () => {
    const items = purchaseScanItems("bill-0001-abcd", co, pages(3), T0);
    expect(items.map((x) => x.type)).toEqual(["purchase_bill", "photo", "photo", "photo", "purchase_read"]);
    expect(items.map((x) => x.created_at)).toEqual([T0, T0 + 1, T0 + 2, T0 + 3, T0 + 4]);
    expect(items.slice(1, 4).every((x) => x.after === "bill-0001-abcd" && photoBody(x).target_kind === "purchase_bill")).toBe(true);
    expect(items[4]!.id).toBe(readItemId("bill-0001-abcd"));
    expect(pathFor(items[0]!)).toBe("/w/ws1/purchases/bills");
    expect(pathFor(items[4]!)).toBe("/w/ws1/purchases/bills/bill-0001-abcd/read");
    expect(photoPath(items[1]!)).toContain("target_kind=purchase_bill");
    expect(photoPath(items[1]!)).toContain("id=page-1-abcdef");
    expect(photoPath(items[1]!)).toContain("offline=1");
    // The bill goes with its phone-made ID and the day it was scanned.
    expect(requestBody(items[0]!)).toEqual({ source: "camera", kind: "goods", written_at: "2026-12-18", id: "bill-0001-abcd", offline: true });
    // Oldest first keeps the page order.
    expect(due(items, T0 + 10, null).map((x) => x.id)).toEqual(items.map((x) => x.id));
  });

  it("is saved all or nothing, once", () => {
    const items = purchaseScanItems("bill-0001-abcd", co, pages(2), T0);
    const d = withPurchaseScan({ outbox: [] }, items);
    expect(d.outbox).toHaveLength(4);
    expect(withPurchaseScan(d, items)).toBe(d);
    // Photo room full: nothing of this bill is kept, and what was there is untouched.
    const big = purchaseScanItems("bill-0002-abcd", co, pages(2, PHOTO_MAX_BYTES), T0 + 100);
    const nearlyFull = { outbox: Array.from({ length: 20 }, (_, i) => purchaseScanItems(`full-${i}-abcdefgh`, co, pages(1, PHOTO_MAX_BYTES - 1), T0)[1]!) };
    expect(nearlyFull.outbox.reduce((t, x) => t + Number(photoBody(x).size_bytes), 0)).toBeLessThan(PHOTOS_TOTAL_MAX_BYTES);
    expect(() => withPurchaseScan(nearlyFull, big)).toThrow(/full/);
  });

  it("is sent bill, pages, read, in that order, when back online", async () => {
    const store = memStore({ outbox: purchaseScanItems("bill-0001-abcd", co, pages(2), T0) });
    const srv = fakeServer();
    const r = await flushOutbox(store, srv.api, { now: () => T0 + 10, upload: srv.upload, photo, timeoutMs: 0 });
    expect(r.sent).toBe(4);
    expect(srv.calls).toEqual(["bill#bill-0001-abcd", "page#page-1-abcdef", "page#page-2-abcdef", "get#bill-0001-abcd", "read#bill-0001-abcd"]);
    expect(srv.bills.get("bill-0001-abcd")).toEqual({ pages: ["page-1-abcdef", "page-2-abcdef"], reads: 1 });
    expect(store.get().outbox).toEqual([]);
  });

  it("never drops a page when the signal goes mid-way, and resends with the same IDs", async () => {
    const store = memStore({ outbox: purchaseScanItems("bill-0001-abcd", co, pages(3), T0) });
    const srv = fakeServer();
    let n = 0;
    const flaky = async (p: string) => {
      if (++n === 2) throw net;
      return srv.upload(p);
    };
    const r1 = await flushOutbox(store, srv.api, { now: () => T0 + 10, upload: flaky, photo, timeoutMs: 0 });
    expect(r1.stopped).toBe(true);
    expect(store.get().outbox.map((x) => x.id)).toEqual(["page-2-abcdef", "page-3-abcdef", readItemId("bill-0001-abcd")]);
    // Not read with a page missing.
    expect(srv.calls.filter((c) => c.startsWith("read#"))).toEqual([]);
    const r2 = await flushOutbox(store, srv.api, { now: () => T0 + 60_000, upload: srv.upload, photo, timeoutMs: 0, force: true });
    expect(r2.sent).toBe(3);
    expect(srv.bills.get("bill-0001-abcd")!.pages).toEqual(["page-1-abcdef", "page-2-abcdef", "page-3-abcdef"]);
  });

  it("holds 'read it' while a page is refused; removing that page lets the rest go", async () => {
    const items = purchaseScanItems("bill-0001-abcd", co, pages(2), T0);
    const store = memStore({ outbox: items });
    const srv = fakeServer();
    const refuseSecond = async (p: string) => {
      if (p.includes("page-2")) throw { status: 413, code: "too_large", message: "a photo must be 5 MB or smaller" };
      return srv.upload(p);
    };
    const r = await flushOutbox(store, srv.api, { now: () => T0 + 10, upload: refuseSecond, photo, timeoutMs: 0 });
    expect(r.refused).toBe(1);
    const left = store.get().outbox;
    expect(left.map((x) => x.id)).toEqual(["page-2-abcdef", readItemId("bill-0001-abcd")]);
    expect(waitingOnRefused(left).has(readItemId("bill-0001-abcd"))).toBe(true);
    expect(srv.calls.some((c) => c.startsWith("read#"))).toBe(false);
    // The person removes the refused page (only it: it has no followers).
    await store.update((d) => withoutItemAndFollowers(d, "page-2-abcdef"));
    expect(store.get().outbox.map((x) => x.id)).toEqual([readItemId("bill-0001-abcd")]);
    const r2 = await flushOutbox(store, srv.api, { now: () => T0 + 20, upload: srv.upload, photo, timeoutMs: 0 });
    expect(r2.sent).toBe(1);
    expect(srv.bills.get("bill-0001-abcd")!.reads).toBe(1);
  });

  it("does not start a second reading when the answer to the first was lost", async () => {
    const srv = fakeServer();
    srv.bills.set("bill-0001-abcd", { pages: ["page-1-abcdef"], reads: 1 });
    const read = purchaseScanItems("bill-0001-abcd", co, pages(1), T0)[2]!;
    const store = memStore({ outbox: [read] });
    const r = await flushOutbox(store, srv.api, { now: () => T0 + 10, upload: srv.upload, photo, timeoutMs: 0 });
    expect(r.sent).toBe(1);
    expect(srv.bills.get("bill-0001-abcd")!.reads).toBe(1);
    expect(srv.calls).toEqual(["get#bill-0001-abcd"]);
  });

  it("removing the bill removes its pages and its 'read it' too", () => {
    const d = { outbox: purchaseScanItems("bill-0001-abcd", co, pages(2), T0) };
    expect(withoutItemAndFollowers(d, "bill-0001-abcd").outbox).toEqual([]);
  });

  it("pages of a bill still waiting are held, not refused, when the server has not got the bill", () => {
    const items = purchaseScanItems("bill-0001-abcd", co, pages(1), T0);
    expect(targetStillWaiting(items, items[1]!)).toBe(true);
    expect(targetStillWaiting(withoutItem({ outbox: items }, "bill-0001-abcd").outbox, items[1]!)).toBe(false);
  });

  it("lists bills waiting on the phone with their pages", () => {
    const a = purchaseScanItems("bill-0001-abcd", co, pages(2), T0);
    const b = purchaseScanItems("bill-0002-abcd", co, pages(1), T0 + 5);
    const w = purchasesWaiting([...a, ...b.slice(1), { ...b[0]!, error: "no" }]);
    expect(w).toEqual([
      { id: "bill-0001-abcd", workspace_id: "ws1", created_at: T0, pages: 2, refused: false },
      { id: "bill-0002-abcd", workspace_id: "ws1", created_at: T0 + 5, pages: 1, refused: true },
    ]);
  });
});

import { describe, expect, it } from "vitest";
import { flushOutbox, OutboxData, OutboxItem, PHOTO_UNREADABLE, refusalText, waitingOnRefused, withoutItemAndFollowers } from "./outbox";
import {
  createItemOf, photoBody, photoBytes, photoHeaders, photoItemFor, photoPath, photoRoomProblem, PHOTO_MAX_BYTES, PHOTOS_TOTAL_MAX_BYTES, photosFor, salesTarget,
  targetStillWaiting, visitTarget, withPhoto, withReplacedDoc,
} from "./photos";
import { withCheckIn, withoutVisitItems } from "./visitsPack";
import { prepareFile, type Painter } from "../shell/pages/attachments/image";

const T0 = Date.UTC(2026, 11, 11, 5, 0); // 11 Dec 2026, 10:30 in India

const doc = (id: string, created_at: number, over: Partial<OutboxItem> = {}): OutboxItem => ({
  id, type: "sales_doc", kind: "order", workspace_id: "ws1", party: { id: "p1", name: "Lakshmi Stores" }, body: { kind: "order", submit: true, parts: [] }, created_at, ...over,
});
const docTarget = (id: string) => ({ kind: "sales_doc" as const, id, workspace_id: "ws1", party: { id: "p1", name: "Lakshmi Stores" }, label: "Order" });
const photo = (items: OutboxItem[], id: string, targetId: string, now = T0, size = 1000) =>
  photoItemFor(items, docTarget(targetId), { id, file_name: "shelf.jpg", size, width: 1600, height: 1200 }, now);

function memStore(init: OutboxData, bytes: Record<string, Blob | null> = {}) {
  let d: OutboxData = structuredClone(init);
  return {
    read: async () => structuredClone(d),
    update: async (f: (x: OutboxData) => OutboxData) => {
      d = f(structuredClone(d));
    },
    get: () => d,
    photo: async (id: string) => (id in bytes ? bytes[id]! : new Blob([new Uint8Array([0xff, 0xd8, 0xff, 0xdb, id.length])], { type: "image/jpeg" })),
  };
}

/** A stand-in server: documents by ID, and files idempotent on their ID (same target and bytes:
 *  the one stored; a file for a thing it does not have: 404). */
function fakeServer() {
  const docs = new Set<string>();
  const files = new Map<string, { target: string; size: number }>();
  const calls: string[] = [];
  const headers = new Map<string, Record<string, string> | undefined>();
  const api = async (_m: string, _p: string, b: unknown) => {
    const id = (b as { id: string }).id;
    calls.push(`doc#${id}`);
    docs.add(id);
    return { id, label: `SO/${docs.size}`, status: "confirmed" };
  };
  const upload = async (p: string, body: Blob, type: string, h?: Record<string, string>) => {
    const u = new URL(p, "http://x");
    const id = u.searchParams.get("id")!;
    headers.set(id, h);
    const target = u.searchParams.get("target_id")!;
    calls.push(`file#${id}`);
    if (type !== "image/jpeg" || !(body instanceof Blob)) throw { status: 400, message: "attach a photo" };
    if (!docs.has(target)) throw { status: 404, code: "not_found", message: "Not found" };
    const had = files.get(id);
    if (had && had.target !== target) throw { status: 409, code: "conflict", message: "this file ID is already used" };
    files.set(id, { target, size: body.size });
    return { id, status: "active" };
  };
  return { docs, files, calls, headers, api, upload };
}
const net = { code: "network", message: "Cannot reach Vahikosha." };

describe("a photo follows the thing it belongs to", () => {
  it("waits for its order, then goes as the file itself with its ID, the offline mark and the day", async () => {
    const d0 = { outbox: [doc("d1", T0)] };
    const ph = photo(d0.outbox, "ph1", "d1", T0 - 50);
    expect(ph.after).toBe("d1");
    expect(ph.created_at).toBe(T0 + 1); // never sorted before its order, even with a clock that went back
    const st = memStore(withPhoto(d0, ph));
    const srv = fakeServer();
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo });
    expect(srv.calls).toEqual(["doc#d1", "file#ph1"]);
    expect(r.sent).toBe(2);
    expect(st.get().outbox).toEqual([]);
    expect(srv.files.get("ph1")).toMatchObject({ target: "d1" });
    const u = new URL(photoPath(ph), "http://x");
    expect(u.pathname).toBe("/w/ws1/attachments");
    expect(Object.fromEntries(u.searchParams)).toEqual({ target_kind: "sales_doc", target_id: "d1", id: "ph1", offline: "1", written_at: "2026-12-11" });
    // The name and caption go as percent-encoded headers, never in the URL.
    expect(photoHeaders(ph)).toEqual({ "X-Vk-File-Name": "shelf.jpg" });
    expect(srv.headers.get("ph1")).toEqual({ "X-Vk-File-Name": "shelf.jpg" });
    // Nothing about where the photo was taken travels with it.
    expect(JSON.stringify(ph)).not.toMatch(/lat|lng|location|gps/i);
  });

  it("waits with its order while the order is refused, and is never sent before it", async () => {
    const d0 = { outbox: [doc("d1", T0)] };
    const st = memStore(withPhoto(d0, photo(d0.outbox, "ph1", "d1")));
    const srv = fakeServer();
    const refuse = async () => {
      throw { status: 422, code: "invalid", message: "Lakshmi Stores is archived in Vahikosha." };
    };
    const r = await flushOutbox(st, refuse, { now: () => T0, upload: srv.upload, photo: st.photo });
    expect(r).toMatchObject({ sent: 0, refused: 1 });
    expect(srv.calls).toEqual([]);
    expect(st.get().outbox.map((x) => [x.id, x.error ?? null])).toEqual([["d1", "Lakshmi Stores is archived in Vahikosha."], ["ph1", null]]);
    expect(waitingOnRefused(st.get().outbox).has("ph1")).toBe(true);
  });

  it("a photo for a visit follows its check-in; a later outcome change does not hold it", async () => {
    const d = withCheckIn({ outbox: [] }, { id: "v1", workspace_id: "ws1", company: null, party: { id: "p1", name: "Lakshmi Stores" }, plan_stop_id: null, location: null, location_status: "denied" }, T0);
    const ph = photoItemFor(d.outbox, visitTarget({ id: "v1", workspace_id: "ws1", party: { id: "p1", name: "Lakshmi Stores" } }), { id: "ph1", file_name: "shop.jpg", size: 10, width: 1, height: 1 }, T0 + 5);
    expect(ph).toMatchObject({ after: "v1", body: { target_kind: "visit", target_id: "v1" } });
    // Photos of a visit already on the server follow nothing.
    expect(photoItemFor([], visitTarget({ id: "v9", workspace_id: "ws1", party: { id: "p", name: "x" } }), { id: "ph2", file_name: "a.jpg", size: 1, width: 1, height: 1 }, T0).after).toBeUndefined();
  });
});

describe("no signal, lost answers and duplicates", () => {
  it("a network failure on a photo keeps it and tries again later; the order is not sent twice", async () => {
    const d0 = { outbox: [doc("d1", T0)] };
    const st = memStore(withPhoto(d0, photo(d0.outbox, "ph1", "d1")));
    const srv = fakeServer();
    let up = 0;
    const flaky = async (p: string, b: Blob, t: string) => {
      if (up++ === 0) throw net;
      return srv.upload(p, b, t);
    };
    let r = await flushOutbox(st, srv.api, { now: () => T0, upload: flaky, photo: st.photo });
    expect(r).toMatchObject({ sent: 1, stopped: true, waiting: 1 });
    expect(st.get().outbox[0]).toMatchObject({ id: "ph1", attempts: 1, next_at: T0 + 5_000, last_problem: "Cannot reach Vahikosha." });
    r = await flushOutbox(st, srv.api, { now: () => T0 + 6_000, upload: flaky, photo: st.photo });
    expect(r.sent).toBe(1);
    expect(srv.calls.filter((c) => c === "doc#d1")).toHaveLength(1);
    expect(st.get().outbox).toEqual([]);
  });

  it("a resend of a photo someone removed meanwhile counts as sent and is never tried again", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1")] });
    const srv = fakeServer();
    srv.docs.add("d1");
    let tries = 0;
    const upload = async () => (tries++, { id: "ph1", target_kind: "sales_doc", target_id: "d1", status: "removed" });
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload, photo: st.photo });
    expect(r.sent).toBe(1);
    expect(st.get().outbox).toEqual([]);
    await flushOutbox(st, srv.api, { now: () => T0 + 60_000, upload, photo: st.photo });
    expect(tries).toBe(1);
  });

  it("the answer was lost: the photo is sent again with the same ID and the server keeps one file", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1")] });
    const srv = fakeServer();
    srv.docs.add("d1");
    let lose = true;
    const upload = async (p: string, b: Blob, t: string) => {
      const v = await srv.upload(p, b, t);
      if (lose) {
        lose = false;
        throw net;
      }
      return v;
    };
    await flushOutbox(st, srv.api, { now: () => T0, upload, photo: st.photo });
    expect(st.get().outbox).toHaveLength(1);
    await flushOutbox(st, srv.api, { now: () => T0 + 10_000, upload, photo: st.photo });
    expect(srv.calls).toEqual(["file#ph1", "file#ph1"]);
    expect(srv.files.size).toBe(1);
    expect(st.get().outbox).toEqual([]);
  });

  it("saving the same photo twice keeps one item", () => {
    const ph = photo([], "ph1", "d1");
    const d = withPhoto(withPhoto({ outbox: [] }, ph), ph);
    expect(d.outbox).toHaveLength(1);
  });

  it("two runs at once send each photo once", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1")] });
    const srv = fakeServer();
    srv.docs.add("d1");
    const [a, b] = await Promise.all([
      flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo }),
      flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo }),
    ]);
    expect(a).toBe(b);
    expect(srv.calls).toEqual(["file#ph1"]);
  });
});

describe("not found while the thing still waits", () => {
  it("a 404 while its order is still in the outbox keeps the photo waiting, not refused", async () => {
    // A photo saved without the link to its order (e.g. brought back from before a password change).
    const ph = { ...photo([], "ph1", "d1"), after: undefined, created_at: T0 - 10 };
    const st = memStore({ outbox: [ph, doc("d1", T0, { next_at: T0 + 60_000, attempts: 1 })] });
    const srv = fakeServer();
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo, force: true });
    expect(r.refused).toBe(0);
    const kept = st.get().outbox.find((x) => x.id === "ph1")!;
    expect(kept.error).toBeUndefined();
    expect(kept.after).toBe("d1");
    expect(kept.last_problem).toMatch(/Waits for/);
    // The order went in the same run; next time the photo goes too.
    await flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo });
    expect(st.get().outbox).toEqual([]);
    expect(srv.files.has("ph1")).toBe(true);
  });

  it("a 404 when its thing is not in the outbox is a refusal, kept with a plain reason", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "gone")] });
    const srv = fakeServer();
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo });
    expect(r.refused).toBe(1);
    expect(st.get().outbox[0]!.error).toMatch(/could not find the order, return request or visit this photo belongs to/);
    expect(targetStillWaiting(st.get().outbox, st.get().outbox[0]!)).toBe(false);
  });

  it("other refusals keep the photo with the server's words; the rest carry on", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1"), doc("d2", T0 + 10)] });
    const srv = fakeServer();
    const upload = async () => {
      throw { status: 400, code: "bad_request", message: "this already has 20 files; remove one before adding another" };
    };
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload, photo: st.photo });
    expect(r).toMatchObject({ sent: 1, refused: 1 });
    expect(st.get().outbox).toEqual([expect.objectContaining({ id: "ph1", error: "this already has 20 files; remove one before adding another" })]);
    expect(refusalText({ status: 409, message: "Conflict" }, "photo")).toMatch(/different file with this photo's ID/);
    expect(refusalText({ status: 403 }, "photo")).toMatch(/cannot add photos/);
  });

  it("bytes that cannot be read back are kept as refused with a plain reason, never dropped", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1")] }, { ph1: null });
    const srv = fakeServer();
    srv.docs.add("d1");
    const r = await flushOutbox(st, srv.api, { now: () => T0, upload: srv.upload, photo: st.photo });
    expect(r.refused).toBe(1);
    expect(srv.calls).toEqual([]);
    expect(st.get().outbox[0]).toMatchObject({ id: "ph1", error_code: PHOTO_UNREADABLE, error: expect.stringMatching(/could not be read on this phone/) });
  });

  it("without a file sender photos wait and everything else still goes", async () => {
    const st = memStore({ outbox: [photo([], "ph1", "d1", T0 - 5), doc("d2", T0)] });
    const srv = fakeServer();
    const r = await flushOutbox(st, srv.api, { now: () => T0 });
    expect(r).toMatchObject({ sent: 1, refused: 0, waiting: 1 });
    expect(st.get().outbox.map((x) => x.id)).toEqual(["ph1"]);
  });
});

describe("room on the phone", () => {
  it("refuses a photo over 5 MB, and one that would pass about 100 MB in all, with clear words", () => {
    expect(photoRoomProblem([], PHOTO_MAX_BYTES + 1)).toMatch(/this photo is larger than 5 MB\. A photo must be 5 MB or smaller/);
    expect(photoRoomProblem([], PHOTO_MAX_BYTES)).toBeNull();
    const full = Array.from({ length: 20 }, (_, i) => photo([], `p${i}`, "d1", T0, PHOTO_MAX_BYTES));
    expect(photoBytes(full)).toBe(PHOTOS_TOTAL_MAX_BYTES);
    expect(photoRoomProblem(full, 1)).toMatch(/Photo storage on this phone is full .*Nothing was lost/);
  });

  it("a photo that does not fit leaves what is saved exactly as it was", () => {
    const full = { outbox: Array.from({ length: 20 }, (_, i) => photo([], `p${i}`, "d1", T0, PHOTO_MAX_BYTES)) };
    const before = structuredClone(full);
    expect(() => withPhoto(full, photo(full.outbox, "new", "d1"))).toThrow(/full/);
    expect(full).toEqual(before);
  });

  it("refused photos still count: they are kept on the phone", () => {
    const items = [{ ...photo([], "a", "d1", T0, 4_000_000), error: "x" }];
    expect(photoBytes(items)).toBe(4_000_000);
  });
});

describe("fixing and removing", () => {
  it("an order fixed under a new ID takes its photos with it", () => {
    const d0 = { outbox: [doc("old", T0, { error: "already used", error_code: "conflict" })] };
    const d1 = withPhoto(d0, photo(d0.outbox, "ph1", "old"));
    const d2 = withReplacedDoc(d1, "old", doc("new", T0));
    expect(d2.outbox.map((x) => x.id).sort()).toEqual(["new", "ph1"]);
    const ph = d2.outbox.find((x) => x.id === "ph1")!;
    expect([ph.after, photoBody(ph).target_id]).toEqual(["new", "new"]);
    expect(createItemOf(d2.outbox, "new")?.id).toBe("new");
  });

  it("removing an order (confirmed by the person) removes its waiting photos with it", () => {
    const d0 = { outbox: [doc("d1", T0), doc("d2", T0 + 1)] };
    const d1 = withPhoto(withPhoto(d0, photo(d0.outbox, "a", "d1")), photo(d0.outbox, "b", "d2"));
    expect(withoutItemAndFollowers(d1, "d1").outbox.map((x) => x.id)).toEqual(["d2", "b"]);
    expect(photosFor(d1.outbox, "d2").map((x) => x.id)).toEqual(["b"]);
  });

  it("removing a visit's check-in removes its photos too", () => {
    const d = withCheckIn({ outbox: [] }, { id: "v1", workspace_id: "ws1", company: null, party: { id: "p1", name: "L" }, plan_stop_id: null, location: null, location_status: "denied" }, T0);
    const ph = photoItemFor(d.outbox, visitTarget({ id: "v1", workspace_id: "ws1", party: { id: "p1", name: "L" } }), { id: "ph1", file_name: "s.jpg", size: 1, width: 1, height: 1 }, T0);
    expect(withoutVisitItems(withPhoto(d, ph), "v1").outbox).toEqual([]);
  });
});

describe("where an offline order's photo is filed", () => {
  it("in the company of the document's first party with products", () => {
    const it = doc("d1", T0, {
      draft: {
        lines: [{ company_id: "co2", product: { id: "x" } }],
        parties: { ws1: { id: "p1", name: "L" }, co2: { id: "p2", name: "L2" } },
      },
    });
    expect(salesTarget(it)).toMatchObject({ kind: "sales_doc", id: "d1", workspace_id: "co2", label: "Order" });
    expect(salesTarget(doc("r1", T0, { kind: "return" }))).toMatchObject({ workspace_id: "ws1", label: "Return request" });
  });
});

describe("the photo is made again on the phone", () => {
  const painter = (out: Blob): Painter & { drawn: number[][] } => {
    const drawn: number[][] = [];
    return {
      drawn,
      decode: async () => ({ width: 4000, height: 3000, source: "bitmap" }),
      encode: async (_s, w, h, q) => (drawn.push([w, h, q]), out),
    };
  };
  it("shrunk to 1600 px as JPEG 0.82 through the canvas: the camera's bytes (with EXIF) are not what is kept", async () => {
    const exif = new Blob([new Uint8Array([0xff, 0xd8, 0xff, 0xe1, 0x45, 0x78, 0x69, 0x66])], { type: "image/jpeg" });
    const clean = new Blob([new Uint8Array([0xff, 0xd8, 0xff, 0xdb])], { type: "image/jpeg" });
    const p = painter(clean);
    const out = await prepareFile(Object.assign(exif, { name: "IMG_1.jpg" }), undefined, p);
    expect(p.drawn).toEqual([[1600, 1200, 0.82]]);
    expect(out.blob).toBe(clean);
    expect(out).toMatchObject({ mime: "image/jpeg", width: 1600, height: 1200 });
    expect(photoRoomProblem([], out.blob.size)).toBeNull();
  });
});

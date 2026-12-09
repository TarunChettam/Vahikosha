import { describe, expect, it } from "vitest";
import { backoffMs, BACKOFF_MAX_MS, classify, cleared, indiaDate, refusalText, due, flushOutbox, OutboxData, OutboxItem, pathFor, requestBody } from "./outbox";

const item = (id: string, created_at: number, over: Partial<OutboxItem> = {}): OutboxItem => ({
  id, type: "sales_doc", kind: "order", workspace_id: "ws1", party: { id: "p1", name: "Lakshmi Stores" }, body: { kind: "order", submit: true, parts: [] }, created_at, ...over,
});

/** The encrypted store, in memory: every read and write is a copy, like the real one. */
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

/** A stand-in server that keeps one document per ID, like POST /sales/docs. */
function fakeServer() {
  const docs = new Map<string, Record<string, unknown>>();
  const calls: string[] = [];
  let n = 0;
  const post = (path: string, body: unknown) => {
    const b = body as { id: string; offline: boolean };
    calls.push(`${path}#${b.id}`);
    if (!b.offline) throw { status: 400, message: "not offline" };
    const found = docs.get(b.id);
    if (found) return found;
    n += 1;
    const doc = { id: b.id, label: `SO/26-27/${String(n).padStart(4, "0")}`, status: "confirmed" };
    docs.set(b.id, doc);
    return doc;
  };
  return { docs, calls, post };
}

const net = { code: "network", message: "Cannot reach Vahikosha." };

describe("which items go, and in what order", () => {
  it("sends oldest first, whatever order they were saved in", async () => {
    const st = memStore({ outbox: [item("c", 30), item("a", 10), item("b", 20)] });
    const srv = fakeServer();
    const r = await flushOutbox(st, async (_m, p, b) => srv.post(p, b), { now: () => 100 });
    expect(r.sent).toBe(3);
    expect(srv.calls).toEqual(["/w/ws1/sales/docs#a", "/w/ws1/sales/docs#b", "/w/ws1/sales/docs#c"]);
    expect(st.get().outbox).toEqual([]);
    expect(st.get().sent!.map((x) => x.label)).toEqual(["SO/26-27/0003", "SO/26-27/0002", "SO/26-27/0001"]);
  });

  it("sends each kind of item to its own place, with its phone ID and the offline mark", () => {
    expect(pathFor({ type: "receipt", workspace_id: "w" })).toBe("/w/w/money/entries");
    expect(pathFor({ type: "follow_up", workspace_id: "w" })).toBe("/w/w/follow-ups");
    expect(pathFor({ type: "sales_doc", workspace_id: "w" })).toBe("/w/w/sales/docs");
    expect(requestBody(item("x1", 1))).toMatchObject({ id: "x1", offline: true, kind: "order", submit: true });
  });

  it("says which day in India a sales document was written on the phone", () => {
    expect(indiaDate(Date.UTC(2026, 11, 3, 18, 29))).toBe("2026-12-03");
    expect(indiaDate(Date.UTC(2026, 11, 3, 18, 30))).toBe("2026-12-04");
    const old = item("o1", Date.UTC(2026, 10, 20, 6, 0));
    expect(requestBody(old).written_at).toBe("2026-11-20");
    expect(requestBody({ ...old, body: { ...old.body, written_at: "2026-11-19" } }).written_at).toBe("2026-11-19");
    expect(requestBody(item("r1", 1, { type: "receipt" }))).not.toHaveProperty("written_at");
  });

  it("leaves items of a business this person cannot open waiting", async () => {
    const st = memStore({ outbox: [item("a", 1, { workspace_id: "other" }), item("b", 2)] });
    const srv = fakeServer();
    const r = await flushOutbox(st, async (_m, p, b) => srv.post(p, b), { workspaces: ["ws1"], now: () => 10 });
    expect(r.sent).toBe(1);
    expect(st.get().outbox.map((x) => x.id)).toEqual(["a"]);
  });
});

describe("failures and trying again", () => {
  it("stops at a network failure, keeps the item, and waits longer each time", async () => {
    const st = memStore({ outbox: [item("a", 1), item("b", 2)] });
    let t = 1_000;
    const calls: string[] = [];
    const down = async (_m: "POST", p: string) => {
      calls.push(p);
      throw net;
    };
    let r = await flushOutbox(st, down, { now: () => t });
    expect(r).toMatchObject({ sent: 0, stopped: true, waiting: 2 });
    expect(calls).toHaveLength(1);
    const a = st.get().outbox.find((x) => x.id === "a")!;
    expect([a.attempts, a.next_at, a.error]).toEqual([1, 1_000 + 5_000, undefined]);
    // Too soon: nothing is sent, and the younger item does not jump the queue.
    r = await flushOutbox(st, down, { now: () => (t = 3_000) });
    expect(calls).toHaveLength(1);
    // After the wait: tried again, and the next wait is twice as long.
    t = 7_000;
    await flushOutbox(st, down, { now: () => t });
    expect(st.get().outbox.find((x) => x.id === "a")).toMatchObject({ attempts: 2, next_at: 7_000 + 10_000 });
    // "Send now" skips the wait; when the signal is back everything goes, in order.
    const srv = fakeServer();
    r = await flushOutbox(st, async (_m, p, b) => srv.post(p, b), { now: () => 8_000, force: true });
    expect(r.sent).toBe(2);
    expect(srv.calls.map((c) => c.split("#")[1])).toEqual(["a", "b"]);
  });

  it("doubles the wait up to fifteen minutes", () => {
    expect([1, 2, 3, 4].map(backoffMs)).toEqual([5_000, 10_000, 20_000, 40_000]);
    expect(backoffMs(30)).toBe(BACKOFF_MAX_MS);
    expect(backoffMs(0)).toBe(0);
  });

  it("tries again on network, timeout, server errors, a lost sign-in and too many requests; anything else is a refusal", () => {
    for (const e of [net, { code: "timeout" }, { status: 500 }, { status: 503 }, { status: 401 }, { status: 429 }, { status: 408 }, {}]) expect(classify(e)).toBe("retry");
    for (const s of [400, 403, 404, 409, 422]) expect(classify({ status: s, code: "x" })).toBe("refused");
  });

  it("treats a server that never answers as a failure to try again", async () => {
    const st = memStore({ outbox: [item("a", 1)] });
    const r = await flushOutbox(st, () => new Promise(() => undefined), { now: () => 5, timeoutMs: 20 });
    expect(r.stopped).toBe(true);
    expect(st.get().outbox[0]).toMatchObject({ id: "a", attempts: 1, last_problem: "Vahikosha took too long to answer." });
  });
});

describe("sending the same item twice makes one document", () => {
  it("the answer was lost: the item stays, is sent again, and the server keeps one", async () => {
    const st = memStore({ outbox: [item("a", 1)] });
    const srv = fakeServer();
    let lose = true;
    const api = async (_m: "POST", p: string, b: unknown) => {
      const v = srv.post(p, b);
      if (lose) {
        lose = false;
        throw net; // the server kept it; the phone never heard back
      }
      return v;
    };
    await flushOutbox(st, api, { now: () => 1 });
    expect(st.get().outbox).toHaveLength(1);
    expect(srv.docs.size).toBe(1);
    const r = await flushOutbox(st, api, { now: () => 1_000_000 });
    expect(r.sent).toBe(1);
    expect(srv.docs.size).toBe(1);
    expect(srv.calls).toHaveLength(2);
    expect(st.get().sent![0]).toMatchObject({ id: "a", label: "SO/26-27/0001" });
  });

  it("two runs at once send each item once", async () => {
    const st = memStore({ outbox: [item("a", 1), item("b", 2)] });
    const srv = fakeServer();
    const api = async (_m: "POST", p: string, b: unknown) => {
      await new Promise((ok) => setTimeout(ok, 5));
      return srv.post(p, b);
    };
    const [x, y] = await Promise.all([flushOutbox(st, api, { now: () => 1 }), flushOutbox(st, api, { now: () => 1 })]);
    expect(x).toBe(y);
    expect(srv.calls).toHaveLength(2);
  });
});

describe("refused items stay until the person acts", () => {
  it("keeps a refused item with the server's reason, and carries on with the rest", async () => {
    const st = memStore({ outbox: [item("bad", 1), item("good", 2)] });
    const srv = fakeServer();
    const api = async (_m: "POST", p: string, b: unknown) => {
      if ((b as { id: string }).id === "bad") throw { status: 400, code: "bad_request", message: "Ceiling Fan has no price for this party yet" };
      return srv.post(p, b);
    };
    const r = await flushOutbox(st, api, { now: () => 1 });
    expect(r).toMatchObject({ sent: 1, refused: 1, waiting: 0 });
    expect(st.get().outbox).toEqual([expect.objectContaining({ id: "bad", error: "Ceiling Fan has no price for this party yet", error_code: "bad_request" })]);
    // Later runs never send it again or drop it.
    await flushOutbox(st, api, { now: () => 10_000_000 });
    expect(st.get().outbox.map((x) => x.id)).toEqual(["bad"]);
    expect(due(st.get().outbox, 10_000_000, null)).toEqual([]);
    // Fixed (or "Try again"): the refusal is cleared, the ID and the time stay.
    const fixed = cleared({ ...st.get().outbox[0]!, attempts: 3, next_at: 9, last_problem: "x" });
    expect(fixed).toEqual(item("bad", 1));
  });

  it("keeps the server's own words (archived party, product no longer sold), never a bare 'not found'", async () => {
    const st = memStore({ outbox: [item("a", 1), item("b", 2), item("c", 3)] });
    const answers: Record<string, unknown> = {
      a: { status: 409, code: "party_archived", message: "Lakshmi Stores is archived in Vahikosha. Unarchive it or choose another party." },
      b: { status: 409, code: "product_unavailable", message: "Ceiling Fan is no longer sold in Demo Traders." },
      c: { status: 404, code: "not_found", message: "not found" },
    };
    await flushOutbox(st, async (_m, _p, b) => Promise.reject(answers[(b as { id: string }).id]), { now: () => 1 });
    const err = Object.fromEntries(st.get().outbox.map((x) => [x.id, [x.error_code, x.error]]));
    expect(err.a).toEqual(["party_archived", "Lakshmi Stores is archived in Vahikosha. Unarchive it or choose another party."]);
    expect(err.b).toEqual(["product_unavailable", "Ceiling Fan is no longer sold in Demo Traders."]);
    expect(err.c![1]).toMatch(/could not find the party or a product/);
    expect(refusalText({ status: 403, message: "" })).toMatch(/Your role/);
  });

  it("keeps a conflict (ID already used) as a refusal, never as a new document", async () => {
    const st = memStore({ outbox: [item("a", 1)] });
    await flushOutbox(st, async () => Promise.reject({ status: 409, code: "conflict", message: "this ID is already used" }), { now: () => 1 });
    expect(st.get().outbox[0]).toMatchObject({ error: "this ID is already used", error_code: "conflict" });
  });
});

describe("300 queued orders through a bad network", () => {
  it("end with exactly 300 documents, none lost or doubled, in the order written", async () => {
    let seed = 20261204;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31) * 100;
    const st = memStore({ outbox: Array.from({ length: 300 }, (_, i) => item(`o${String(i).padStart(4, "0")}`, 1_000 + i)) });
    const srv = fakeServer();
    let lostReq = 0, lostAns = 0, dup = 0;
    const api = async (_m: "POST", p: string, b: unknown) => {
      const roll = rnd();
      if (roll < 15) {
        lostReq++;
        throw net;
      }
      const v = srv.post(p, b);
      if (roll < 30) {
        lostAns++;
        throw { status: 502, message: "Bad gateway" };
      }
      if (roll < 45) {
        dup++;
        srv.post(p, b);
      }
      return v;
    };
    let t = 0;
    for (let round = 0; round < 10_000 && st.get().outbox.length; round++) {
      t += BACKOFF_MAX_MS; // time passes between tries
      await flushOutbox(st, api, { now: () => t });
    }
    expect(st.get().outbox).toEqual([]);
    expect(lostReq > 10 && lostAns > 10 && dup > 10).toBe(true);
    expect(srv.docs.size).toBe(300);
    // Numbers were given in the order the orders were written.
    const byId = [...srv.docs.values()].sort((a, b) => String(a.id).localeCompare(String(b.id)));
    expect(byId.map((d) => d.label)).toEqual(byId.map((_, i) => `SO/26-27/${String(i + 1).padStart(4, "0")}`));
  });
});

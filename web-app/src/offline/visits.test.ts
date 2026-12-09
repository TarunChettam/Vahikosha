import { describe, expect, it } from "vitest";
import { due, flushOutbox, indiaDate, OutboxItem, pathFor, methodFor, requestBody, sendMineAnyway, waitingOnRefused, alreadyApplied } from "./outbox";
import {
  canRecord, changeableToday, changeOffline, dayVisits, earlierVisits, lastItemOf, planFor, progress, prunedVisits, VisitData, VisitsPack, visitsPackDue, withCheckIn, withOutcomeChange, withoutVisitItems,
  LocalVisit, PackStop,
} from "./visitsPack";

/** The encrypted store, in memory: every read and write is a copy, like the real one. */
function memStore(init: VisitData) {
  let d: VisitData = structuredClone(init);
  return {
    read: async () => structuredClone(d),
    update: async (f: (x: VisitData) => VisitData) => {
      d = f(structuredClone(d));
    },
    get: () => d,
    set: (f: (x: VisitData) => VisitData) => {
      d = f(structuredClone(d));
    },
  };
}

type SrvVisit = { id: string; party_id: string; outcome: string | null; note: string | null; next_visit_on: string | null; status: "ok" | "cancelled"; version: number; written_at: string | null };

/** A stand-in for api/routes.rs: POST /visits keeps one visit per ID (same party again: the same
 *  visit; another party: 409); PATCH needs the current version (missing: 400, stale: 409). */
function visitServer() {
  const visits = new Map<string, SrvVisit>();
  const calls: string[] = [];
  const bodies: Record<string, unknown>[] = [];
  const api = async (m: string, p: string, b?: unknown): Promise<unknown> => {
    calls.push(`${m} ${p}`);
    const body = (b ?? {}) as Record<string, unknown>;
    if (m !== "GET") bodies.push(body);
    const one = p.match(/^\/w\/[^/]+\/visits\/([^/]+)$/);
    if (m === "POST" && /\/visits$/.test(p)) {
      if (body.offline !== true || typeof body.written_at !== "string") throw { status: 400, message: "offline and written_at expected" };
      const id = String(body.id);
      const found = visits.get(id);
      if (found) {
        if (found.party_id !== body.party_id) throw { status: 409, code: "conflict", message: "this ID is already used" };
        return { ...found };
      }
      const v: SrvVisit = { id, party_id: String(body.party_id), outcome: (body.outcome as string) ?? null, note: null, next_visit_on: null, status: "ok", version: 1, written_at: body.written_at as string };
      visits.set(id, v);
      return { ...v };
    }
    if (one) {
      const v = visits.get(decodeURIComponent(one[1]!));
      if (!v) throw { status: 404, code: "not_found", message: "not found" };
      if (m === "GET") return { ...v };
      if (m === "PATCH") {
        if ("id" in body) throw { status: 400, message: "a change does not carry an ID" };
        if (body.version == null) throw { status: 400, code: "bad_request", message: "send the version you are changing" };
        if (body.version !== v.version) throw { status: 409, code: "conflict", message: "someone else changed this visit. Open it again to see the latest." };
        for (const k of ["outcome", "note", "next_visit_on"] as const) if (k in body) v[k] = (body[k] as string | null) ?? null;
        v.version++;
        return { ...v };
      }
    }
    throw { status: 404, message: "no such route" };
  };
  return { visits, calls, bodies, api };
}

const net = { code: "network", message: "Cannot reach Vahikosha." };
const T0 = Date.UTC(2026, 11, 9, 4, 30); // 10:00 in India, 9 Dec 2026
const party = { id: "p1", name: "Lakshmi Stores" };
const checkIn = (id: string, over: Partial<Parameters<typeof withCheckIn>[1]> = {}) => ({
  id, workspace_id: "ws1", company: "Demo Traders", party, plan_stop_id: "s1", location: { lat: 12.3, lng: 76.6, accuracy_m: 12 }, location_status: "ok" as const, ...over,
});
const localOf = (d: VisitData, id: string) => d.my_visits!.find((v) => v.id === id)!;
const change = (outcome: string, note: string | null = null, next_visit_on: string | null = null) => ({ outcome, note, next_visit_on });
let n = 0;
const nextId = () => `c${++n}`;

describe("a check-in and its later outcome go in order, with the server's version", () => {
  it("sends the check-in first, then the outcome change with the version from the check-in's answer", async () => {
    let d: VisitData = { outbox: [] };
    d = withCheckIn(d, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("order_taken", "Wants 2 cartons"), { id: nextId(), now: T0 + 60_000 });
    const st = memStore(d);
    const srv = visitServer();
    const r = await flushOutbox(st, srv.api, { now: () => T0 + 120_000 });
    expect(r).toMatchObject({ sent: 2, refused: 0, waiting: 0 });
    expect(srv.calls).toEqual(["POST /w/ws1/visits", "PATCH /w/ws1/visits/v1"]);
    expect(srv.bodies[0]).toMatchObject({ id: "v1", offline: true, written_at: "2026-12-09", checked_in_at: T0, party_id: "p1", plan_stop_id: "s1", location_status: "ok", location: { lat: 12.3, lng: 76.6, accuracy_m: 12 } });
    expect(srv.bodies[1]).toMatchObject({ version: 1, offline: true, written_at: "2026-12-09", outcome: "order_taken", note: "Wants 2 cartons" });
    expect(srv.visits.get("v1")).toMatchObject({ outcome: "order_taken", version: 2 });
    expect(st.get().outbox).toEqual([]);
    expect(st.get().visit_versions).toEqual({ v1: 2 });
  });

  it("a check-in without a location says why, and sends no coordinates", () => {
    const d = withCheckIn({ outbox: [] }, checkIn("v1", { location: null, location_status: "denied" }), T0);
    const body = requestBody(d.outbox[0]!);
    expect(body).toMatchObject({ location_status: "denied" });
    expect(body).not.toHaveProperty("location");
    // A reading with a non-ok status is never sent either.
    const d2 = withCheckIn({ outbox: [] }, checkIn("v2", { location_status: "timeout" }), T0);
    expect(requestBody(d2.outbox[0]!)).not.toHaveProperty("location");
    expect(d2.my_visits![0]!.accuracy_m).toBeNull();
  });

  it("goes to the visit's own address, by PATCH, with the India date it was written and no outbox ID", () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "chg", now: Date.UTC(2026, 11, 9, 18, 29) });
    const ch = d.outbox[1]!;
    expect([methodFor(ch), pathFor(ch)]).toEqual(["PATCH", "/w/ws1/visits/v1"]);
    expect([methodFor(d.outbox[0]!), pathFor(d.outbox[0]!)]).toEqual(["POST", "/w/ws1/visits"]);
    const body = requestBody(ch);
    expect(body).not.toHaveProperty("id");
    expect(body.written_at).toBe("2026-12-09"); // 23:59 in India
    expect(ch.after).toBe("v1");
    expect(body).not.toHaveProperty("version"); // comes from the check-in's answer
  });

  it("never sends a change before its check-in, even when the phone's clock went back", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    // The clock went back 10 minutes: the change still sorts after the check-in.
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "chg", now: T0 - 600_000 });
    expect(d.outbox[1]!.created_at).toBeGreaterThan(d.outbox[0]!.created_at);
    // Even an item saved out of order (older than the one it follows) waits for it.
    const odd: OutboxItem = { ...d.outbox[1]!, id: "odd", created_at: 1 };
    const st = memStore({ ...d, outbox: [d.outbox[0]!, odd] });
    const srv = visitServer();
    srv.visits.clear();
    await flushOutbox(st, srv.api, { now: () => T0 });
    expect(srv.calls).toEqual(["POST /w/ws1/visits"]);
    expect(st.get().outbox.map((x) => [x.id, x.body.version, x.after])).toEqual([["odd", 1, undefined]]);
    await flushOutbox(st, srv.api, { now: () => T0 });
    expect(srv.calls).toEqual(["POST /w/ws1/visits", "PATCH /w/ws1/visits/v1"]);
    expect(st.get().outbox).toEqual([]);
  });

  it("chains several changes: each takes the version from the one before", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("follow_up", null, "2026-12-12"), { id: "a", now: T0 + 1 });
    d = withOutcomeChange(d, localOf(d, "v1"), change("order_taken", "Changed mind"), { id: "b", now: T0 + 2 });
    expect(d.outbox.map((x) => [x.id, x.after])).toEqual([["v1", undefined], ["a", "v1"], ["b", "a"]]);
    expect(localOf(d, "v1")).toMatchObject({ outcome: "order_taken", note: "Changed mind" });
    const st = memStore(d);
    const srv = visitServer();
    await flushOutbox(st, srv.api, { now: () => T0 + 10 });
    expect(srv.bodies.map((b) => b.version ?? null)).toEqual([null, 1, 2]);
    expect(srv.visits.get("v1")).toMatchObject({ outcome: "order_taken", note: "Changed mind", version: 3 });
    expect(st.get().visit_versions).toEqual({ v1: 3 });
  });

  it("a change to a visit already on the server carries the latest version the phone knows", () => {
    const v: LocalVisit = { id: "v9", workspace_id: "ws1", company: null, party, plan_stop_id: null, checked_in_at: T0, location_status: "ok", accuracy_m: 5, outcome: null, note: null, next_visit_on: null };
    const d1 = withOutcomeChange({ outbox: [], visit_versions: { v9: 4 } }, v, change("no_order"), { id: "x", now: T0, knownVersion: 3 });
    expect(d1.outbox[0]!.body.version).toBe(4);
    expect(d1.outbox[0]!.after).toBeUndefined();
    const d2 = withOutcomeChange({ outbox: [] }, v, change("no_order"), { id: "x", now: T0, knownVersion: 6 });
    expect(d2.outbox[0]!.body.version).toBe(6);
    // The phone keeps its own copy until the change reaches the server.
    expect(d2.my_visits).toEqual([{ ...v, outcome: "no_order" }]);
  });

  it("saves the same check-in once", () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withCheckIn(d, checkIn("v1"), T0 + 5);
    expect(d.outbox).toHaveLength(1);
    expect(d.my_visits).toHaveLength(1);
  });
});

describe("no signal, lost answers and retries", () => {
  it("keeps both items through a network failure and sends them in order later", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("shop_closed"), { id: "c", now: T0 + 1 });
    const st = memStore(d);
    const calls: string[] = [];
    let r = await flushOutbox(st, async (m, p) => (calls.push(`${m} ${p}`), Promise.reject(net)), { now: () => T0 + 5 });
    expect(r).toMatchObject({ sent: 0, stopped: true, waiting: 2 });
    expect(calls).toEqual(["POST /w/ws1/visits"]);
    expect(st.get().outbox.map((x) => [x.id, x.attempts ?? 0])).toEqual([["v1", 1], ["c", 0]]);
    const srv = visitServer();
    r = await flushOutbox(st, srv.api, { now: () => T0 + 60_000 });
    expect(r.sent).toBe(2);
    expect(srv.visits.get("v1")).toMatchObject({ outcome: "shop_closed", version: 2 });
  });

  it("the check-in's answer was lost: sent again, still one visit, and the change follows with its version", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "c", now: T0 + 1 });
    const st = memStore(d);
    const srv = visitServer();
    let lose = true;
    const api = async (m: string, p: string, b?: unknown) => {
      const v = await srv.api(m, p, b);
      if (lose) {
        lose = false;
        throw { status: 502, message: "Bad gateway" };
      }
      return v;
    };
    await flushOutbox(st, api, { now: () => T0 + 5 });
    expect(srv.visits.size).toBe(1);
    expect(st.get().outbox).toHaveLength(2);
    await flushOutbox(st, api, { now: () => T0 + 60_000 });
    expect(srv.visits.size).toBe(1);
    expect(srv.calls).toEqual(["POST /w/ws1/visits", "POST /w/ws1/visits", "PATCH /w/ws1/visits/v1"]);
    expect(st.get().outbox).toEqual([]);
  });

  it("the change's answer was lost: the resend is a conflict, the server already has it, so it counts as sent", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("payment_collected", "Paid cash"), { id: "c", now: T0 + 1 });
    const st = memStore(d);
    const srv = visitServer();
    let lose = false;
    const api = async (m: string, p: string, b?: unknown) => {
      const v = await srv.api(m, p, b);
      if (m === "PATCH" && !lose) {
        lose = true;
        throw net;
      }
      return v;
    };
    await flushOutbox(st, api, { now: () => T0 + 5 });
    expect(st.get().outbox.map((x) => x.id)).toEqual(["c"]);
    expect(srv.visits.get("v1")!.version).toBe(2);
    const r = await flushOutbox(st, api, { now: () => T0 + 60_000 });
    expect(r).toMatchObject({ sent: 1, refused: 0 });
    expect(srv.calls.slice(-2)).toEqual(["PATCH /w/ws1/visits/v1", "GET /w/ws1/visits/v1"]);
    expect(srv.visits.get("v1")).toMatchObject({ outcome: "payment_collected", note: "Paid cash", version: 2 });
    expect(st.get().outbox).toEqual([]);
    expect(st.get().visit_versions).toEqual({ v1: 2 });
  });

  it("a conflict check that cannot reach the server is tried again later, not refused", async () => {
    const it: OutboxItem = { id: "c", type: "visit_change", visit_id: "v1", workspace_id: "ws1", party, created_at: T0, body: { outcome: "no_order", version: 1 } };
    const st = memStore({ outbox: [it] });
    const r = await flushOutbox(st, async (m) => Promise.reject(m === "GET" ? net : { status: 409, code: "conflict", message: "someone else changed this visit." }), { now: () => T0 });
    expect(r.stopped).toBe(true);
    expect(st.get().outbox[0]).toMatchObject({ id: "c", attempts: 1 });
    expect(st.get().outbox[0]!.error).toBeUndefined();
  });
});

describe("conflicts and refusals are kept for the person, never dropped", () => {
  it("someone else changed the visit: the change is kept, refused, and what follows it waits; 'send mine anyway' sends it over the latest", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    const srv = visitServer();
    const st = memStore(d);
    await flushOutbox(st, srv.api, { now: () => T0 });
    // The manager changes the outcome in the office.
    srv.visits.get("v1")!.outcome = "not_met";
    srv.visits.get("v1")!.version = 2;
    d = st.get();
    d = withOutcomeChange(d, localOf(d, "v1"), change("order_taken"), { id: "c1", now: T0 + 1 });
    d = withOutcomeChange(d, localOf(d, "v1"), change("order_taken", "2 cartons"), { id: "c2", now: T0 + 2 });
    expect(d.outbox[0]!.body.version).toBe(1);
    st.set(() => d);
    const r = await flushOutbox(st, srv.api, { now: () => T0 + 10 });
    expect(r).toMatchObject({ sent: 0, refused: 1 });
    const [c1, c2] = st.get().outbox;
    expect(c1).toMatchObject({ id: "c1", error_code: "conflict", error: "someone else changed this visit. Open it again to see the latest." });
    expect(c2!.error).toBeUndefined();
    expect(waitingOnRefused(st.get().outbox)).toEqual(new Set(["c2"]));
    expect(due(st.get().outbox, T0 + 1e9, null)).toEqual([]);
    expect(srv.visits.get("v1")!.outcome).toBe("not_met");
    // Later runs never send either of them by themselves.
    await flushOutbox(st, srv.api, { now: () => T0 + 1e9 });
    expect(st.get().outbox).toHaveLength(2);
    // The person chooses theirs: it is sent over the latest version, then the one after it.
    st.set((x) => ({ ...x, outbox: x.outbox.map((i) => (i.id === "c1" ? sendMineAnyway(i) : i)) }));
    const r2 = await flushOutbox(st, srv.api, { now: () => T0 + 2e9 });
    expect(r2.sent).toBe(2);
    expect(srv.visits.get("v1")).toMatchObject({ outcome: "order_taken", note: "2 cartons", version: 4 });
  });

  it("a refused check-in keeps its server reason; its changes wait; removing it removes them and the visit on the phone", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "c", now: T0 + 1 });
    d = withCheckIn(d, checkIn("v2", { party: { id: "p2", name: "Sri Ganesh" } }), T0 + 2);
    const st = memStore(d);
    const srv = visitServer();
    const api = async (m: string, p: string, b?: unknown) => {
      if ((b as { party_id?: string } | undefined)?.party_id === "p1") throw { status: 404, code: "not_found", message: "not found" };
      return srv.api(m, p, b);
    };
    const r = await flushOutbox(st, api, { now: () => T0 + 10 });
    expect(r).toMatchObject({ sent: 1, refused: 1 });
    expect(st.get().outbox.map((x) => x.id)).toEqual(["v1", "c"]);
    expect(st.get().outbox[0]!.error).toMatch(/could not find this party or visit/);
    expect(srv.calls).toEqual(["POST /w/ws1/visits"]); // v2 only; the change to v1 never went
    const after = withoutVisitItems(st.get(), "v1");
    expect(after.outbox).toEqual([]);
    expect(after.my_visits!.map((v) => v.id)).toEqual(["v2"]);
  });

  it("removing a refused change puts the visit on the phone back as it was", () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("order_taken", "first"), { id: "a", now: T0 + 1 });
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order", "second"), { id: "b", now: T0 + 2 });
    const back = withoutVisitItems(d, "b");
    expect(back.outbox.map((x) => x.id)).toEqual(["v1", "a"]);
    expect(localOf(back, "v1")).toMatchObject({ outcome: "order_taken", note: "first" });
    const back2 = withoutVisitItems(d, "a");
    expect(back2.outbox.map((x) => x.id)).toEqual(["v1"]);
    expect(localOf(back2, "v1")).toMatchObject({ outcome: null, note: null });
  });

  it("a check-in at an archived party is kept, refused, with the server's message", async () => {
    const d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    const st = memStore(d);
    const msg = "Lakshmi Stores is archived in Vahikosha. Unarchive it or choose another party.";
    const r = await flushOutbox(st, async () => Promise.reject({ status: 409, code: "party_archived", message: msg }), { now: () => T0 });
    expect(r).toMatchObject({ sent: 0, refused: 1 });
    expect(st.get().outbox[0]).toMatchObject({ id: "v1", error: msg, error_code: "party_archived" });
    expect(st.get().my_visits!.map((v) => v.id)).toEqual(["v1"]);
  });

  it("a visit answer that hides times or says it was recorded late changes nothing for the phone", async () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "c", now: T0 + 1 });
    const st = memStore(d);
    const srv = visitServer();
    const api = async (m: string, p: string, b?: unknown) => ({ ...((await srv.api(m, p, b)) as object), times_hidden: true, recorded_late: true });
    expect(await flushOutbox(st, api, { now: () => T0 + 2 })).toMatchObject({ sent: 2, refused: 0 });
    expect(st.get().visit_versions).toEqual({ v1: 2 });
  });

  it("a change on another day is refused with words that say why", async () => {
    const it: OutboxItem = { id: "c", type: "visit_change", visit_id: "v1", workspace_id: "ws1", party, created_at: T0, body: { outcome: "no_order", version: 1 } };
    const st = memStore({ outbox: [it] });
    await flushOutbox(st, async () => Promise.reject({ status: 403, code: "forbidden", message: "forbidden" }), { now: () => T0 });
    expect(st.get().outbox[0]!.error).toMatch(/only on the day of the visit/);
  });

  it("only counts a conflict as sent when every field already matches", () => {
    const it: OutboxItem = { id: "c", type: "visit_change", visit_id: "v1", workspace_id: "ws1", party, created_at: T0, body: { outcome: "no_order", note: "  x ", next_visit_on: null } };
    expect(alreadyApplied(it, { status: "ok", outcome: "no_order", note: "x", next_visit_on: null })).toBe(true);
    expect(alreadyApplied(it, { status: "ok", outcome: "no_order", note: "y", next_visit_on: null })).toBe(false);
    expect(alreadyApplied(it, { status: "cancelled", outcome: "no_order", note: "x", next_visit_on: null })).toBe(false);
  });
});

describe("40 visits with changes through a bad network", () => {
  it("end with 40 visits, each with its last outcome, none lost or doubled", async () => {
    let seed = 20261209;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31) * 100;
    let d: VisitData = { outbox: [] };
    const want: Record<string, string> = {};
    const outcomes = ["order_taken", "no_order", "follow_up", "shop_closed"];
    for (let i = 0; i < 40; i++) {
      const id = `v${String(i).padStart(2, "0")}`;
      d = withCheckIn(d, checkIn(id, { party: { id: `p${i}`, name: `Party ${i}` } }), T0 + i * 1000);
      for (let k = 0; k < i % 3; k++) {
        const o = outcomes[(i + k) % 4]!;
        d = withOutcomeChange(d, localOf(d, id), change(o), { id: `${id}-c${k}`, now: T0 + i * 1000 + k + 1 });
        want[id] = o;
      }
    }
    const st = memStore(d);
    const srv = visitServer();
    let lostReq = 0, lostAns = 0;
    const api = async (m: string, p: string, b?: unknown) => {
      const roll = rnd();
      if (roll < 15) {
        lostReq++;
        throw net;
      }
      const v = await srv.api(m, p, b);
      if (roll < 30) {
        lostAns++;
        throw { status: 503, message: "busy" };
      }
      return v;
    };
    let t = T0;
    for (let round = 0; round < 5_000 && st.get().outbox.length; round++) {
      t += 15 * 60_000;
      await flushOutbox(st, api, { now: () => t });
    }
    expect(st.get().outbox).toEqual([]);
    expect(lostReq > 5 && lostAns > 5).toBe(true);
    expect(srv.visits.size).toBe(40);
    for (const [id, o] of Object.entries(want)) expect(srv.visits.get(id)!.outcome).toBe(o);
    for (const v of srv.visits.values()) expect(st.get().visit_versions?.[v.id]).toBe(v.version);
  });
});

// ---------- the pack and the day's screen ----------

const stop = (id: string, partyId: string, over: Partial<PackStop> = {}): PackStop => ({
  id, position: 0, status: "planned", skip_reason: null, route: null, workspace_id: "ws1", company: { id: "ws1", name: "Demo Traders" },
  party: { id: partyId, name: partyId, address: null, city: null, phone: null }, location_set: false, balance_receivable_paise: null, pending_orders: null,
  last_visit: null, visits: [], ...over,
});
const pack = (over: Partial<VisitsPack> = {}): VisitsPack => ({
  generated_at: T0, today: "2026-12-09", tomorrow: "2026-12-10", me: { id: "u1", name: "Sunil" }, made_at: T0, workspace_id: "ws1",
  plans: [
    { id: "pl1", date: "2026-12-09", notes: null, version: 1, progress: { visited: 1, skipped: 1, planned: 1, total: 3 }, stops: [
      stop("s1", "p1", { status: "visited", visits: [{ id: "srv1", workspace_id: "ws1", party: { id: "p1", name: "p1" }, plan_stop_id: "s1", checked_in_at: T0 - 3600_000, location_status: "ok", outcome: "no_order", note: null, next_visit_on: null, status: "ok", version: 2 }] }),
      stop("s2", "p2"),
      stop("s3", "p3", { status: "skipped", skip_reason: "Closed on Wednesdays" }),
    ] },
    { id: null, date: "2026-12-10", notes: null, version: null, progress: { visited: 0, skipped: 0, planned: 0, total: 0 }, stops: [] },
  ],
  companies: [{ id: "ws1", name: "Demo Traders", parties: [] }], routes: [], ...over,
});

describe("today's visits on the phone", () => {
  it("picks today's plan from the copy, and says when the copy is from another day", () => {
    expect(planFor(pack(), T0)).toMatchObject({ day: "2026-12-09", stale: false, plan: { id: "pl1" } });
    const tomorrow = planFor(pack(), T0 + 86_400_000);
    expect(tomorrow).toMatchObject({ day: "2026-12-10", stale: true });
    expect(tomorrow.plan!.date).toBe("2026-12-10");
    expect(planFor(pack(), T0 + 3 * 86_400_000).plan).toBeNull();
  });

  it("counts visits made on this phone in the progress, once each", () => {
    let d: VisitData = { outbox: [] };
    d = withCheckIn(d, checkIn("v2", { plan_stop_id: "s2", party: { id: "p2", name: "p2" } }), T0);
    d = withCheckIn(d, checkIn("v3", { plan_stop_id: null, party: { id: "p9", name: "p9" } }), T0 + 1);
    const shown = dayVisits(pack(), d, "2026-12-09");
    expect(shown.map((v) => [v.id, v.pending])).toEqual([["srv1", false], ["v2", true], ["v3", true]]);
    expect(progress(pack().plans[0]!, shown)).toEqual({ visited: 2, skipped: 1, total: 3 });
    expect(progress(null, shown)).toEqual({ visited: 0, skipped: 0, total: 0 });
  });

  it("shows the phone's copy of a visit while it has unsent changes, then the server's", () => {
    const p = pack();
    const srvVisit = p.plans[0]!.stops[0]!.visits[0]!;
    let d: VisitData = { outbox: [] };
    const shown0 = dayVisits(p, d, "2026-12-09")[0]!;
    expect(shown0).toMatchObject({ id: "srv1", version: 2, outcome: "no_order" });
    d = withOutcomeChange(d, shown0, change("order_taken"), { id: "c", now: T0, knownVersion: shown0.version });
    expect(d.outbox[0]!.body.version).toBe(2);
    expect(dayVisits(p, d, "2026-12-09")[0]).toMatchObject({ id: "srv1", outcome: "order_taken", pending: true });
    // Sent: the server's copy shows again, with the newer version the phone was told.
    d = { ...d, outbox: [], visit_versions: { srv1: 3 } };
    expect(dayVisits(p, d, "2026-12-09")[0]).toMatchObject({ id: srvVisit.id, pending: false, version: 3 });
  });

  it("counts check-ins waiting to send, but not one the server refused (shown as not accepted)", () => {
    let d: VisitData = { outbox: [] };
    d = withCheckIn(d, checkIn("v2", { plan_stop_id: "s2", party: { id: "p2", name: "p2" } }), T0);
    expect(progress(pack().plans[0]!, dayVisits(pack(), d, "2026-12-09")).visited).toBe(2);
    d = { ...d, outbox: d.outbox.map((x) => ({ ...x, error: "Lakshmi Stores is archived in Vahikosha.", error_code: "party_archived" })) };
    const shown = dayVisits(pack(), d, "2026-12-09");
    expect(shown.find((v) => v.id === "v2")).toMatchObject({ refused: "Lakshmi Stores is archived in Vahikosha.", pending: true });
    expect(progress(pack().plans[0]!, shown)).toEqual({ visited: 1, skipped: 1, total: 3 });
    // A refused outcome change does not undo an accepted check-in.
    let d2 = withCheckIn({ outbox: [] }, checkIn("v3", { plan_stop_id: "s2", party: { id: "p2", name: "p2" } }), T0);
    d2 = withOutcomeChange({ ...d2, outbox: [] }, localOf(d2, "v3"), change("no_order"), { id: "c", now: T0 + 1, knownVersion: 1 });
    d2 = { ...d2, outbox: d2.outbox.map((x) => ({ ...x, error: "x" })) };
    expect(progress(pack().plans[0]!, dayVisits(pack(), d2, "2026-12-09")).visited).toBe(2);
    expect(earlierVisits(d, "2026-12-10")[0]!.refused).toBe("Lakshmi Stores is archived in Vahikosha.");
  });

  it("a cancelled visit does not count", () => {
    const p = pack();
    p.plans[0]!.stops[0]!.status = "planned";
    p.plans[0]!.stops[0]!.visits[0]!.status = "cancelled";
    expect(progress(p.plans[0]!, dayVisits(p, { outbox: [] }, "2026-12-09")).visited).toBe(0);
  });

  it("fetches the pack again when there is none, another company's, an old one, or a new day began", () => {
    expect(visitsPackDue(null, "ws1", T0, 60_000)).toBe(true);
    expect(visitsPackDue(pack(), "ws2", T0, 60_000)).toBe(true);
    expect(visitsPackDue(pack(), "ws1", T0 + 120_000, 60_000)).toBe(true);
    expect(visitsPackDue(pack(), "ws1", T0 + 30_000, 60_000)).toBe(false);
    expect(visitsPackDue(pack({ made_at: T0 + 13 * 3600_000 }), "ws1", T0 + 14 * 3600_000, 86_400_000)).toBe(true); // past midnight in India
  });

  it("forgets the phone's older visits once sent, and never ones with unsent work", () => {
    let d: VisitData = { outbox: [] };
    d = withCheckIn(d, checkIn("old-sent"), T0 - 4 * 86_400_000);
    d = withCheckIn(d, checkIn("old-unsent"), T0 - 4 * 86_400_000 + 1);
    d = withCheckIn(d, checkIn("three-days"), T0 - 3 * 86_400_000);
    d = withCheckIn(d, checkIn("today"), T0);
    d = { ...d, outbox: d.outbox.filter((x) => x.id === "old-unsent"), visit_versions: { "old-sent": 1, "three-days": 2, today: 1 } };
    const kept = prunedVisits(d, pack());
    expect(kept.my_visits!.map((v) => v.id)).toEqual(["old-unsent", "three-days", "today"]);
    expect(kept.visit_versions).toEqual({ "three-days": 2, today: 1 });
    // Earlier days are listed apart from today's, newest first, with the version the phone knows.
    expect(earlierVisits({ ...d, ...kept }, "2026-12-09").map((v) => [v.id, v.pending, v.version])).toEqual([["three-days", false, 2], ["old-unsent", true, null]]);
  });

  it("lets the person change an outcome only on the visit's day (India)", () => {
    expect(changeableToday(T0, T0 + 3600_000)).toBe(true);
    expect(changeableToday(T0, T0 + 14 * 3600_000)).toBe(false);
    expect(indiaDate(T0 + 13 * 3600_000)).toBe("2026-12-09");
  });

  it("offers an offline change on the visit's day; up to 3 days later only to someone who may edit visits; then says why not", () => {
    const v = { checked_in_at: T0, workspace_id: "ws1" };
    const day = 86_400_000;
    const plain = pack();
    const editor = pack({ can_edit_visits: true });
    expect(changeOffline(v, T0 + 3600_000, plain)).toEqual({ ok: true });
    expect(changeOffline(v, T0 + day, plain)).toMatchObject({ ok: false, why: expect.stringMatching(/only on the day of the visit/) });
    expect(changeOffline(v, T0 + 3 * day, editor)).toEqual({ ok: true });
    expect(changeOffline({ ...v, workspace_id: "ws2" }, T0 + day, editor)).toMatchObject({ ok: false }); // edit right known for ws1 only
    expect(changeOffline(v, T0 + 4 * day, editor)).toMatchObject({ ok: false, why: expect.stringMatching(/More than 3 days/) });
    const look = pack({ companies: [{ id: "ws1", name: "Demo Traders", can_record: false, parties: [] }] });
    expect(changeOffline(v, T0, look)).toMatchObject({ ok: false, why: expect.stringMatching(/cannot record/) });
  });

  it("hides check-in for companies where the person cannot record visits (an older pack without the flag: allowed)", () => {
    const p = pack({ companies: [{ id: "ws1", name: "A", can_record: true, parties: [] }, { id: "ws2", name: "B", can_record: false, parties: [] }, { id: "ws3", name: "C", parties: [] }] });
    expect([canRecord(p, "ws1"), canRecord(p, "ws2"), canRecord(p, "ws3")]).toEqual([true, false, true]);
  });

  it("finds the visit's last unsent item", () => {
    let d = withCheckIn({ outbox: [] }, checkIn("v1"), T0);
    expect(lastItemOf(d, "v1")!.id).toBe("v1");
    d = withOutcomeChange(d, localOf(d, "v1"), change("no_order"), { id: "z", now: T0 + 5 });
    expect(lastItemOf(d, "v1")!.id).toBe("z");
    expect(lastItemOf(d, "v2")).toBeNull();
  });
});

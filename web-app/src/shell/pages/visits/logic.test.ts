import { afterEach, describe, expect, it, vi } from "vitest";
import { GEO_OPTIONS, takeLocationOnce } from "./geo";
import {
  addDays, addStop, areaText, checkInInput, daysText, distanceText, farChip, geoErrorStatus, indiaDate, isClash, isDenied, isStale, lastVisitText,
  latestVisit, linkPatch, loadedText, moveItem, movedText, osmLink, outcomeFormOf, outcomePatch, outcomeProblems, planPut, progressPercent,
  progressText, readingToLocation, routeCreate, routePatch, routeProblems, sameStops, setLocationBlocker, startOf, stopActions, suggestedOutcome,
  telHref, timeText, visitHistoryText, weekdayOf, whereText, type RouteForm,
} from "./logic";
import type { PlanStop, Visit } from "./types";

const visit = (over: Partial<Visit> = {}): Visit => ({
  id: "v1", workspace_id: "w1", company: { id: "w1", name: "Demo Traders" }, party: { id: "p1", name: "Hampi Tiles" }, person: { id: "u1", name: "Ravi" },
  plan_stop_id: "s1", checked_in_at: Date.UTC(2026, 11, 9, 5, 0), checked_out_at: null, visit_date: "2026-12-09", written_at: null,
  location_status: "ok", location: { lat: 12.3052, lng: 76.6552, accuracy_m: 14 }, location_hidden: false, distance_m: 42, far: false,
  outcome: null, note: null, next_visit_on: null, links: [], status: "ok", cancel_reason: null, cancelled_at: null, cancelled_by: null,
  offline: false, attachments: [], created_at: 0, updated_at: 0, updated_by: null, version: 3,
  can: { edit: true, cancel: true, set_party_location: true }, ...over,
});

const stop = (over: Partial<PlanStop> = {}): PlanStop => ({
  id: "s1", position: 0, status: "planned", skip_reason: null, route: null, workspace_id: "w1", company: { id: "w1", name: "Demo Traders" },
  party: { id: "p1", name: "Hampi Tiles", address: "12 MG Road, Mysuru", city: null, phone: "98450 98450", archived: false },
  location_set: false, balance_receivable_paise: null, pending_orders: null, last_visit: null, visits: [], ...over,
});

afterEach(() => vi.useRealTimers());

describe("the check-in", () => {
  const geoOk = { location: { lat: 12.3, lng: 76.6, accuracy_m: 9 }, location_status: "ok" as const };
  it("sends the phone-made ID, the time pressed and the one reading", () => {
    const b = checkInInput({ id: "abc12345", workspaceId: "w1", partyId: "p1", planStopId: "s1", now: 1_765_000_000_000, geo: geoOk });
    expect(b).toEqual({ id: "abc12345", workspace_id: "w1", party_id: "p1", plan_stop_id: "s1", checked_in_at: 1_765_000_000_000, location: geoOk.location, location_status: "ok", offline: false });
    expect("written_at" in b).toBe(false);
  });
  it("still checks in when the location was refused or timed out, with that status and no coordinates", () => {
    for (const st of ["denied", "unavailable", "timeout"] as const) {
      const b = checkInInput({ id: "abc12345", workspaceId: "w1", partyId: "p1", now: 1, geo: { location: null, location_status: st } });
      expect(b.location).toBeNull();
      expect(b.location_status).toBe(st);
      expect(b.plan_stop_id).toBeNull();
    }
    // "ok" without a reading is never sent as ok.
    expect(checkInInput({ id: "abc12345", workspaceId: "w1", partyId: "p1", now: 1, geo: { location: null, location_status: "ok" } }).location_status).toBe("unavailable");
  });
  it("an offline check-in says the India date the phone saved it", () => {
    const at = Date.UTC(2026, 11, 9, 20, 0); // 01:30 on 10 Dec in India
    const b = checkInInput({ id: "abc12345", workspaceId: "w1", partyId: "p1", now: at, geo: geoOk, offline: true });
    expect(b.offline).toBe(true);
    expect(b.written_at).toBe("2026-12-10");
    expect(checkInInput({ id: "abc12345", workspaceId: "w1", partyId: "p1", now: at, geo: geoOk, offline: true, writtenAt: "2026-12-09" }).written_at).toBe("2026-12-09");
  });
  it("maps the browser's error codes and rejects readings that are not real", () => {
    expect([1, 2, 3, 99, undefined].map((c) => geoErrorStatus(c))).toEqual(["denied", "unavailable", "timeout", "unavailable", "unavailable"]);
    expect(readingToLocation({ latitude: 12.30521234, longitude: 76.65521299, accuracy: 14.66 })).toEqual({ lat: 12.305212, lng: 76.655213, accuracy_m: 14.7 });
    expect(readingToLocation({ latitude: 91, longitude: 0, accuracy: 1 })).toBeNull();
    expect(readingToLocation({ latitude: 0, longitude: 181, accuracy: 1 })).toBeNull();
    expect(readingToLocation({ latitude: 0, longitude: 0, accuracy: -1 })).toBeNull();
    expect(readingToLocation({ latitude: Number.NaN, longitude: 0, accuracy: 1 })).toBeNull();
  });
});

describe("taking the location", () => {
  it("asks once with getCurrentPosition, high accuracy, 15 s and maximumAge 0; never watchPosition", async () => {
    const asked: unknown[] = [];
    const watchPosition = vi.fn();
    const geo = {
      getCurrentPosition: (ok: PositionCallback, _f: unknown, o: PositionOptions) => (asked.push(o), ok({ coords: { latitude: 12, longitude: 76, accuracy: 20 } } as GeolocationPosition)),
      watchPosition,
    } as unknown as Geolocation;
    expect(await takeLocationOnce(geo)).toEqual({ location: { lat: 12, lng: 76, accuracy_m: 20 }, location_status: "ok" });
    expect(asked).toEqual([GEO_OPTIONS]);
    expect(GEO_OPTIONS).toEqual({ enableHighAccuracy: true, timeout: 15_000, maximumAge: 0 });
    expect(watchPosition).not.toHaveBeenCalled();
  });
  it("a refusal or timeout comes back as the status, never as a failure", async () => {
    const fail = (code: number) => ({ getCurrentPosition: (_ok: unknown, f: PositionErrorCallback) => f({ code } as GeolocationPositionError) }) as unknown as Geolocation;
    expect(await takeLocationOnce(fail(1))).toEqual({ location: null, location_status: "denied" });
    expect(await takeLocationOnce(fail(3))).toEqual({ location: null, location_status: "timeout" });
    expect(await takeLocationOnce(null)).toEqual({ location: null, location_status: "unavailable" });
  });
  it("gives up with a timeout if the browser never answers", async () => {
    vi.useFakeTimers();
    const p = takeLocationOnce({ getCurrentPosition: () => undefined } as unknown as Geolocation, 60_000);
    await vi.advanceTimersByTimeAsync(60_001);
    expect(await p).toEqual({ location: null, location_status: "timeout" });
  });
});

describe("the outcome sheet", () => {
  const v = visit({ outcome: "follow_up", note: "Call back", next_visit_on: "2026-12-12" });
  it("sends only what changed, with the version it opened at", () => {
    const init = outcomeFormOf(v);
    expect(outcomePatch(init, init, 3)).toBeNull();
    expect(outcomePatch(init, { ...init, note: "  Call back " }, 3)).toBeNull();
    expect(outcomePatch(init, { ...init, outcome: "order_taken" }, 3)).toEqual({ version: 3, outcome: "order_taken" });
    expect(outcomePatch(init, { ...init, note: "", next_visit_on: "" }, 7)).toEqual({ version: 7, note: null, next_visit_on: null });
  });
  it("checks the next visit date", () => {
    const f = { outcome: "" as const, note: "", next_visit_on: "" };
    expect(outcomeProblems(f, "2026-12-09")).toEqual({});
    expect(outcomeProblems({ ...f, next_visit_on: "2026-12-08" }, "2026-12-09").next_visit_on).toMatch(/before today/);
    expect(outcomeProblems({ ...f, next_visit_on: "2028-01-01" }, "2026-12-09").next_visit_on).toMatch(/within a year/);
    expect(outcomeProblems({ ...f, next_visit_on: "2026-12-09" }, "2026-12-09")).toEqual({});
  });
  it("links an order or receipt, and suggests an outcome only when none is chosen", () => {
    expect(linkPatch("order", "d1", 4)).toEqual({ version: 4, links: [{ kind: "order", target_id: "d1" }] });
    expect(suggestedOutcome("", "order")).toBe("order_taken");
    expect(suggestedOutcome(null, "money")).toBe("payment_collected");
    expect(suggestedOutcome("no_order", "order")).toBe("no_order");
  });
});

describe("progress and stop cards", () => {
  it("reads as 'n of m visited'", () => {
    expect(progressText({ visited: 4, skipped: 0, planned: 5, total: 9 })).toBe("4 of 9 visited");
    expect(progressText({ visited: 4, skipped: 2, planned: 3, total: 9 })).toBe("4 of 9 visited, 2 skipped");
    expect(progressText({ visited: 0, skipped: 0, planned: 0, total: 0 })).toBe("No stops planned");
    expect(progressPercent({ visited: 4, skipped: 2, planned: 3, total: 9 })).toBe(67);
    expect(progressPercent({ visited: 0, skipped: 0, planned: 0, total: 0 })).toBe(0);
  });
  it("offers check-in until visited, skip only when planned, undo skip when skipped", () => {
    expect(stopActions(stop(), true)).toEqual({ checkIn: true, skip: true, unskip: false, outcome: false });
    expect(stopActions(stop({ status: "skipped" }), true)).toEqual({ checkIn: true, skip: false, unskip: true, outcome: false });
    expect(stopActions(stop({ status: "visited", visits: [visit()] }), true)).toEqual({ checkIn: false, skip: false, unskip: false, outcome: true });
    expect(stopActions(stop(), false)).toEqual({ checkIn: false, skip: false, unskip: false, outcome: false });
  });
  it("finds the latest visit that counts", () => {
    const a = visit({ id: "a", checked_in_at: 1 });
    const b = visit({ id: "b", checked_in_at: 3, status: "cancelled" });
    const c = visit({ id: "c", checked_in_at: 2 });
    expect(latestVisit({ visits: [a, b, c] })?.id).toBe("c");
    expect(latestVisit({ visits: [b] })).toBeNull();
  });
  it("shows the last visit by anyone, and the area and phone plainly", () => {
    expect(lastVisitText(null)).toBe("Not visited yet");
    expect(lastVisitText({ at: 0, date: "2026-12-01", outcome: "order_taken", person: { id: "u2", name: "Asha" } }, "u1")).toBe("01-12-2026 · Order taken · by Asha");
    expect(lastVisitText({ at: 0, date: "2026-12-01", outcome: null, person: { id: "u1", name: "Ravi" } }, "u1")).toBe("01-12-2026 · by you");
    expect(areaText({ city: " Mysuru ", address: "x" })).toBe("Mysuru");
    expect(areaText({ city: null, address: "12 MG Road, Mysuru" })).toBe("12 MG Road");
    expect(areaText({})).toBeNull();
    expect(telHref("98450 98450")).toBe("tel:9845098450");
    expect(telHref("12")).toBeNull();
  });
});

describe("distances, the far chip and the map link", () => {
  it("reads distances in metres and kilometres", () => {
    expect(distanceText(42.4)).toBe("42 m");
    expect(distanceText(999)).toBe("999 m");
    expect(distanceText(1640)).toBe("1.6 km");
    expect(distanceText(12_400)).toBe("12 km");
    expect(distanceText(null)).toBe("—");
  });
  it("chips a far visit only", () => {
    expect(farChip({ far: true, distance_m: 1640 })).toEqual({ label: "Far: 1.6 km from shop", tone: "warning" });
    expect(farChip({ far: true, distance_m: null })?.label).toBe("Far from shop");
    expect(farChip({ far: false, distance_m: 40 })).toBeNull();
    expect(farChip({ far: null, distance_m: null })).toBeNull();
  });
  it("links OpenStreetMap only when coordinates were given", () => {
    expect(osmLink({ lat: 12.3052, lng: 76.6552 })).toBe("https://www.openstreetmap.org/?mlat=12.3052&mlon=76.6552#map=18/12.3052/76.6552");
    expect(osmLink(null)).toBeNull();
    expect(osmLink({ lat: Number.NaN, lng: 1 })).toBeNull();
    expect(osmLink({ lat: 95, lng: 1 })).toBeNull();
  });
  it("says where the visit was without coordinates for others", () => {
    expect(whereText(visit())).toBe("Location taken, within 14 m, 42 m from shop");
    expect(whereText(visit({ location: null, location_hidden: true, distance_m: null, far: true }))).toBe("Location taken");
    expect(whereText(visit({ location: null, location_hidden: true, distance_m: null, far: false }))).toBe("Near the shop");
    expect(whereText(visit({ location: null, location_status: "denied", distance_m: null, far: null }))).toBe("Location not allowed on this phone");
  });
  it("lets the shop location be set only from a good reading", () => {
    expect(setLocationBlocker(visit(), visit().checked_in_at! + 3_600_000)).toBeNull();
    expect(setLocationBlocker(visit({ location: { lat: 1, lng: 2, accuracy_m: 240 } }), 0)).toMatch(/240 m/);
    expect(setLocationBlocker(visit({ status: "cancelled" }))).toMatch(/cancelled/);
    expect(setLocationBlocker(visit({ location_status: "timeout", location: null }))).toMatch(/no location/);
    expect(setLocationBlocker(visit({ can: { edit: true, cancel: true, set_party_location: false } }), visit().checked_in_at!)).toMatch(/manager/);
    expect(setLocationBlocker(visit(), visit().checked_in_at! + 8 * 86_400_000)).toMatch(/7 days/);
  });
});

describe("plans", () => {
  const a = { workspace_id: "w1", party_id: "p1" };
  const b = { workspace_id: "w2", party_id: "p1" };
  it("adds a party once per company", () => {
    expect(addStop([a], b)).toEqual({ list: [a, b], added: true });
    expect(addStop([a, b], { ...a })).toEqual({ list: [a, b], added: false });
    expect(sameStops([a, b], [a, b])).toBe(true);
    expect(sameStops([a, b], [b, a])).toBe(false);
  });
  it("builds the PUT body with the version opened (none for a new plan)", () => {
    expect(planPut({ date: "2026-12-09", personId: null, stops: [{ ...a, name: "x" } as typeof a], notes: "  ", version: null }))
      .toEqual({ date: "2026-12-09", stops: [a], notes: null });
    expect(planPut({ date: "2026-12-09", personId: "u2", stops: [], notes: "Market day", version: 4 }))
      .toEqual({ date: "2026-12-09", person_id: "u2", stops: [], notes: "Market day", version: 4 });
  });
  it("says what loading a beat did", () => {
    expect(loadedText({ added: 6, already_planned: 2, not_in_scope: 1, archived: 0 })).toBe("Added 6 parties; 2 already planned; 1 not among this person's parties.");
    expect(loadedText({ added: 1, already_planned: 0, not_in_scope: 0, archived: 0 })).toBe("Added 1 party.");
    expect(loadedText({ added: 0, already_planned: 0, not_in_scope: 2, archived: 0, not_in_scope_names: ["Hampi Tiles", "Kaveri Paints"] }))
      .toBe("Added 0 parties; 2 not among this person's parties (Hampi Tiles, Kaveri Paints).");
  });
});

describe("reordering stops", () => {
  it("moves up and down, and not past the ends", () => {
    expect(moveItem(["a", "b", "c"], 1, -1)).toEqual(["b", "a", "c"]);
    expect(moveItem(["a", "b", "c"], 1, 1)).toEqual(["a", "c", "b"]);
    const l = ["a", "b"];
    expect(moveItem(l, 0, -1)).toBe(l);
    expect(moveItem(l, 1, 1)).toBe(l);
    expect(movedText("Hampi Tiles", 2, 8)).toBe("Hampi Tiles moved to 3 of 8");
  });
});

describe("routes", () => {
  const init: RouteForm = { workspace_id: "w1", name: "Mysuru North", days: ["thu", "mon"], assigned_to: "u1", notes: "", stops: [{ party_id: "p1", name: "A" }, { party_id: "p2", name: "B" }] };
  it("sends only the fields that changed, with the version", () => {
    expect(routePatch(init, { ...init }, 2)).toBeNull();
    expect(routePatch(init, { ...init, days: ["mon", "thu"] }, 2)).toBeNull();
    expect(routePatch(init, { ...init, stops: [...init.stops].reverse() }, 2)).toEqual({ version: 2, stops: ["p2", "p1"] });
    expect(routePatch(init, { ...init, name: " Mysuru N ", assigned_to: "" }, 5)).toEqual({ version: 5, name: "Mysuru N", assigned_to: null });
    expect(routePatch(init, { ...init, days: ["sun", "mon"] }, 2)).toEqual({ version: 2, days: ["mon", "sun"] });
  });
  it("creates with every field and checks the name", () => {
    expect(routeCreate(init)).toEqual({ workspace_id: "w1", name: "Mysuru North", days: ["mon", "thu"], assigned_to: "u1", notes: null, stops: ["p1", "p2"] });
    expect(routeProblems({ ...init, name: " " }).name).toMatch(/name/);
    expect(routeProblems(init)).toEqual({});
  });
  it("reads days plainly", () => {
    expect(daysText(["thu", "mon"])).toBe("Mon, Thu");
    expect(daysText([])).toBe("Any day");
    expect(weekdayOf("2026-12-09")).toBe("wed");
    expect(weekdayOf("nope")).toBeNull();
  });
});

describe("dates, errors, history and where the section opens", () => {
  it("counts days in India time", () => {
    expect(indiaDate(Date.UTC(2026, 11, 9, 18, 29))).toBe("2026-12-09");
    expect(indiaDate(Date.UTC(2026, 11, 9, 18, 31))).toBe("2026-12-10");
    expect(timeText(Date.UTC(2026, 11, 9, 5, 12))).toBe("10:42");
    expect(addDays("2026-12-30", 3)).toBe("2027-01-02");
    expect(isStale(null, 1)).toBe(false);
    expect(isStale(0, 11 * 60_000)).toBe(true);
    expect(isStale(0, 9 * 60_000)).toBe(false);
  });
  it("tells a clash and a refusal apart from other errors", () => {
    expect(isClash("someone else changed this visit. Open it again to see the latest.")).toBe(true);
    expect(isClash("this plan was changed or already exists. Open it again to see the latest.")).toBe(true);
    expect(isClash("Mysuru North is already a route here")).toBe(false);
    expect(isClash("this ID is already used")).toBe(false);
    expect(isDenied("you do not have permission to do this")).toBe(true);
    expect(isDenied({ status: 403, message: "x" })).toBe(true);
    expect(isDenied("not found")).toBe(false);
  });
  it("tells the visit's history plainly", () => {
    expect(visitHistoryText("visit.checked_in", { location_status: "denied", offline: true, written_at: "2026-12-08" }))
      .toBe("Checked in: Location not allowed on this phone · written offline on 08-12-2026");
    expect(visitHistoryText("visit.changed", { changed: ["outcome", "next_visit_on"], links_added: [{}] })).toBe("Changed: outcome, next visit · 1 link added");
    expect(visitHistoryText("visit.changed", { changed: [], links_added: [{}, {}] })).toBe("Changed: 2 links added");
    expect(visitHistoryText("visit.cancelled", { reason: "Wrong party" })).toBe("Cancelled: Wrong party");
  });
  it("opens on a tab or a beat", () => {
    expect(startOf(null)).toEqual({ tab: "today", view: { page: "tabs" } });
    expect(startOf("team")).toEqual({ tab: "team", view: { page: "tabs" } });
    expect(startOf("route:r1")).toEqual({ tab: "routes", view: { page: "route", id: "r1" } });
    expect(startOf("route:new")).toEqual({ tab: "routes", view: { page: "route", id: null } });
    expect(startOf("bogus")).toEqual({ tab: "today", view: { page: "tabs" } });
  });
});

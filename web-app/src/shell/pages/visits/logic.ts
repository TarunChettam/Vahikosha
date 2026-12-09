// Routes & Visits rules that are not about how things look: outcome names, the check-in request,
// how a location reading or its failure is recorded, distances, progress, reordering stops and
// turning the forms into the requests the server takes (only the fields that changed, with the
// version the person opened). Kept free of React and the browser so it can be tested, and so the
// offline desk can build the very same check-in.
//
// Location is taken only at check-in: one reading, at that moment. Nothing here watches or
// tracks a position. Nothing here writes to Tally.

import type { Day, LastVisit, Location, LocationStatus, Outcome, Plan, PlanStop, Route, Visit, VisitInput, VisitLink } from "./types";

type Tone = "neutral" | "success" | "warning" | "danger" | "info";

// ---------- names ----------

export const OUTCOMES: { id: Outcome; label: string; tone: Tone }[] = [
  { id: "order_taken", label: "Order taken", tone: "success" },
  { id: "payment_collected", label: "Payment collected", tone: "success" },
  { id: "follow_up", label: "Follow up", tone: "info" },
  { id: "no_order", label: "No order", tone: "neutral" },
  { id: "shop_closed", label: "Shop closed", tone: "warning" },
  { id: "not_met", label: "Not met", tone: "warning" },
  { id: "other", label: "Other", tone: "neutral" },
];

export function outcomeLabel(o: Outcome | null | undefined): string {
  if (!o) return "No outcome yet";
  return OUTCOMES.find((x) => x.id === o)?.label ?? o.replace(/_/g, " ");
}

export function outcomeTone(o: Outcome | null | undefined): Tone {
  return OUTCOMES.find((x) => x.id === o)?.tone ?? "neutral";
}

export const LOCATION_TEXT: Record<LocationStatus, string> = {
  ok: "Location taken",
  denied: "Location not allowed on this phone",
  unavailable: "Location not available",
  timeout: "Location took too long",
};

export const DAYS: { id: Day; short: string; long: string }[] = [
  { id: "mon", short: "Mon", long: "Monday" },
  { id: "tue", short: "Tue", long: "Tuesday" },
  { id: "wed", short: "Wed", long: "Wednesday" },
  { id: "thu", short: "Thu", long: "Thursday" },
  { id: "fri", short: "Fri", long: "Friday" },
  { id: "sat", short: "Sat", long: "Saturday" },
  { id: "sun", short: "Sun", long: "Sunday" },
];

/** "Mon, Thu" in week order, or "Any day". */
export function daysText(days: Day[] | null | undefined): string {
  const set = new Set(days ?? []);
  const out = DAYS.filter((d) => set.has(d.id)).map((d) => d.short);
  return out.length ? out.join(", ") : "Any day";
}

/** The weekday of an ISO date (read as a calendar date, not a time). */
export function weekdayOf(iso: string): Day | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return null;
  const d = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
  if (Number.isNaN(d.getTime())) return null;
  return (["sun", "mon", "tue", "wed", "thu", "fri", "sat"] as const)[d.getUTCDay()]!;
}

export const SKIP_REASONS = ["Shop closed", "Owner not available", "Ran out of time", "Asked to come another day"];

// ---------- dates and times (India) ----------

const IST_MS = 330 * 60_000;

/** The India date of a moment, which is what the server counts days in. */
export function indiaDate(ms: number): string {
  return new Date(ms + IST_MS).toISOString().slice(0, 10);
}

export function addDays(iso: string, n: number): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return iso;
  return new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + n)).toISOString().slice(0, 10);
}

/** "10:42" in India time. */
export function timeText(ms: number | null | undefined): string {
  if (!ms) return "—";
  const d = new Date(ms + IST_MS);
  return `${String(d.getUTCHours()).padStart(2, "0")}:${String(d.getUTCMinutes()).padStart(2, "0")}`;
}

/** Shown in place of a time the viewer may not see. */
export const TIME_HIDDEN = "time hidden";
export const TIME_HIDDEN_WHY = "Visit times are shown only to the person who visited and to managers.";

/** "12-12-2026" for an ISO date. */
export function dmyIso(iso: string | null | undefined): string {
  if (!iso || iso.length < 10) return "—";
  return `${iso.slice(8, 10)}-${iso.slice(5, 7)}-${iso.slice(0, 4)}`;
}

/** Whether what is on screen was loaded long enough ago to say so. */
export function isStale(loadedAt: number | null, now: number, maxMs = 10 * 60_000): boolean {
  return loadedAt != null && now - loadedAt > maxMs;
}

// ---------- the location reading ----------

export type GeoResult = { location: Location | null; location_status: LocationStatus };

/** The browser's GeolocationPositionError code as the status the server keeps. */
export function geoErrorStatus(code: number | null | undefined): LocationStatus {
  if (code === 1) return "denied";
  if (code === 3) return "timeout";
  return "unavailable";
}

const round = (v: number, places: number) => Math.round(v * 10 ** places) / 10 ** places;

/** A reading from the browser as the server takes it, or null when it is not a real reading. */
export function readingToLocation(c: { latitude: number; longitude: number; accuracy: number } | null | undefined): Location | null {
  if (!c) return null;
  const { latitude: lat, longitude: lng, accuracy } = c;
  if (![lat, lng, accuracy].every((x) => typeof x === "number" && Number.isFinite(x))) return null;
  if (lat < -90 || lat > 90 || lng < -180 || lng > 180 || accuracy < 0) return null;
  // Six decimals is about 10 cm: plenty, and keeps the request plain.
  return { lat: round(lat, 6), lng: round(lng, 6), accuracy_m: Math.max(0, round(accuracy, 1)) };
}

export function geoFromReading(c: Parameters<typeof readingToLocation>[0]): GeoResult {
  const location = readingToLocation(c);
  return location ? { location, location_status: "ok" } : { location: null, location_status: "unavailable" };
}

// ---------- the check-in ----------

/** An ID made on this device: a resend of the same check-in stores one visit. */
export function makeVisitId(rand: () => string = () => crypto.randomUUID()): string {
  return rand();
}

/**
 * The POST /visits body for a check-in. The same function serves the online screen and the
 * offline desk: offline check-ins say the India date the phone saved them (written_at).
 */
export function checkInInput(a: {
  id: string; workspaceId: string; partyId: string; planStopId?: string | null; now: number; geo: GeoResult; offline?: boolean; writtenAt?: string;
}): VisitInput {
  const ok = a.geo.location_status === "ok" && !!a.geo.location;
  const body: VisitInput = {
    id: a.id,
    workspace_id: a.workspaceId,
    party_id: a.partyId,
    plan_stop_id: a.planStopId ?? null,
    checked_in_at: a.now,
    location: ok ? a.geo.location : null,
    location_status: ok ? "ok" : a.geo.location_status === "ok" ? "unavailable" : a.geo.location_status,
    offline: !!a.offline,
  };
  if (a.offline) body.written_at = a.writtenAt ?? indiaDate(a.now);
  return body;
}

// ---------- the outcome ----------

export type OutcomeForm = { outcome: Outcome | ""; note: string; next_visit_on: string };

export function outcomeFormOf(v: Pick<Visit, "outcome" | "note" | "next_visit_on">): OutcomeForm {
  return { outcome: v.outcome ?? "", note: v.note ?? "", next_visit_on: v.next_visit_on ?? "" };
}

export function outcomeProblems(f: OutcomeForm, today: string): { next_visit_on?: string; note?: string } {
  const out: { next_visit_on?: string; note?: string } = {};
  if (f.next_visit_on && !/^\d{4}-\d{2}-\d{2}$/.test(f.next_visit_on)) out.next_visit_on = "Choose a date.";
  else if (f.next_visit_on && f.next_visit_on < today) out.next_visit_on = "The next visit cannot be before today.";
  else if (f.next_visit_on && f.next_visit_on > addDays(today, 365)) out.next_visit_on = "Choose a date within a year.";
  if (f.note.length > 2000) out.note = "Keep the note under 2000 characters.";
  return out;
}

/**
 * PATCH /visits/{id} body: only what changed since the sheet opened, with the version it opened
 * at, so a save never overwrites a change the person did not see. Null when nothing changed.
 */
export function outcomePatch(initial: OutcomeForm, f: OutcomeForm, version: number): Record<string, unknown> | null {
  const body: Record<string, unknown> = { version };
  if (f.outcome !== initial.outcome) body.outcome = f.outcome || null;
  if (f.note.trim() !== initial.note.trim()) body.note = f.note.trim() || null;
  if (f.next_visit_on !== initial.next_visit_on) body.next_visit_on = f.next_visit_on || null;
  return Object.keys(body).length > 1 ? body : null;
}

/** PATCH body that only adds a link (an order or receipt made during the visit). Links are only
 *  ever added, never replace anything, so this may go with the latest version. */
export function linkPatch(kind: VisitLink["kind"], targetId: string, version: number) {
  return { version, links: [{ kind, target_id: targetId }] };
}

/** After an order or receipt is linked, the outcome to suggest (only when none is chosen yet). */
export function suggestedOutcome(current: Outcome | "" | null, kind: VisitLink["kind"]): Outcome | "" {
  if (current) return current;
  return kind === "order" ? "order_taken" : kind === "money" ? "payment_collected" : "";
}

export function linkCount(links: VisitLink[], kind: VisitLink["kind"]): number {
  return links.filter((l) => l.kind === kind).length;
}

// ---------- distances and the "far" chip ----------

/** "120 m", "1.6 km", "12 km". */
export function distanceText(m: number | null | undefined): string {
  if (m == null || !Number.isFinite(m)) return "—";
  if (m < 1000) return `${Math.round(m)} m`;
  const km = m / 1000;
  return `${km < 10 ? km.toFixed(1) : Math.round(km)} km`;
}

export function accuracyText(m: number | null | undefined): string {
  return m == null || !Number.isFinite(m) ? "" : `within ${distanceText(m)}`;
}

/** The chip for a visit far from the party's saved location; null when near or unknown. */
export function farChip(v: Pick<Visit, "far" | "distance_m">): { label: string; tone: Tone } | null {
  if (v.far !== true) return null;
  return { label: v.distance_m != null ? `Far: ${distanceText(v.distance_m)} from shop` : "Far from shop", tone: "warning" };
}

/** A plain OpenStreetMap link to the coordinates, only when there are coordinates to show. */
export function osmLink(loc: { lat: number; lng: number } | null | undefined): string | null {
  if (!loc || !Number.isFinite(loc.lat) || !Number.isFinite(loc.lng)) return null;
  if (Math.abs(loc.lat) > 90 || Math.abs(loc.lng) > 180) return null;
  const lat = round(loc.lat, 6);
  const lng = round(loc.lng, 6);
  return `https://www.openstreetmap.org/?mlat=${lat}&mlon=${lng}#map=18/${lat}/${lng}`;
}

/** One line for where the visit was: the reading's status, accuracy and distance. */
export function whereText(v: Pick<Visit, "location_status" | "location" | "location_hidden" | "distance_m" | "far">): string {
  if (v.location_status !== "ok") return LOCATION_TEXT[v.location_status];
  // "Far from shop" is the far chip's to say; the text never repeats it.
  if (v.location_hidden) return v.far === false ? "Near the shop" : "Location taken";
  const bits = ["Location taken"];
  if (v.location?.accuracy_m != null) bits.push(accuracyText(v.location.accuracy_m));
  if (v.distance_m != null) bits.push(`${distanceText(v.distance_m)} from shop`);
  return bits.join(", ");
}

export const SET_LOCATION_MAX_ACCURACY_M = 100;
/** A shop location is set only from a visit at most this old. */
export const SET_LOCATION_MAX_AGE_MS = 7 * 86_400_000;

/** Why "Set shop location from this visit" cannot be used, or null when it can. The server
 *  decides (can.set_party_location); this only says why not, in words. */
export function setLocationBlocker(v: Visit, now: number = Date.now()): string | null {
  if (v.status !== "ok") return "This visit was cancelled.";
  if (v.location_status !== "ok") return "This visit has no location.";
  if (!v.location) return "Only the person who visited or a manager can use this visit's location.";
  if (v.location.accuracy_m != null && v.location.accuracy_m > SET_LOCATION_MAX_ACCURACY_M) {
    return `This reading was accurate only to ${distanceText(v.location.accuracy_m)}; a shop location needs ${SET_LOCATION_MAX_ACCURACY_M} m or better.`;
  }
  if (v.checked_in_at != null && now - v.checked_in_at > SET_LOCATION_MAX_AGE_MS) return "This visit is more than 7 days old; use a recent visit.";
  return v.can.set_party_location ? null : "Only a manager can change a saved shop location, and only the visit's own person or a manager can set the first one.";
}

// ---------- plans and progress ----------

/** "4 of 9 visited" (and how many were skipped). */
export function progressText(p: Plan["progress"]): string {
  if (!p.total) return "No stops planned";
  const head = `${p.visited} of ${p.total} visited`;
  return p.skipped ? `${head}, ${p.skipped} skipped` : head;
}

export function progressPercent(p: Plan["progress"]): number {
  return p.total ? Math.round(((p.visited + p.skipped) / p.total) * 100) : 0;
}

/** The latest visit of the stop that counts (not cancelled), if any. */
export function latestVisit(stop: Pick<PlanStop, "visits">): Visit | null {
  const ok = stop.visits.filter((v) => v.status === "ok");
  return ok.length ? ok.reduce((a, b) => ((b.checked_in_at ?? 0) > (a.checked_in_at ?? 0) ? b : a)) : null;
}

/** What a stop card offers. */
export function stopActions(stop: PlanStop, canEdit: boolean) {
  const visited = stop.status === "visited";
  return {
    checkIn: canEdit && !visited,
    skip: canEdit && stop.status === "planned",
    unskip: canEdit && stop.status === "skipped",
    outcome: visited && !!latestVisit(stop)?.can.edit,
  };
}

/** "12-12-2026 · Order taken · by Ravi" (or "by you"). */
export function lastVisitText(lv: LastVisit, meId?: string | null): string {
  if (!lv) return "Not visited yet";
  const who = lv.person?.id && lv.person.id === meId ? "you" : lv.person?.name ?? null;
  return [dmyIso(lv.date), lv.outcome ? outcomeLabel(lv.outcome) : null, who ? `by ${who}` : null].filter(Boolean).join(" · ");
}

/** City, else the first part of the address. */
export function areaText(p: { city?: string | null; address?: string | null }): string | null {
  if (p.city?.trim()) return p.city.trim();
  const first = p.address?.split(/[,\n]/).map((x) => x.trim()).find(Boolean);
  return first ?? null;
}

export function telHref(phone: string | null | undefined): string | null {
  const t = phone?.replace(/[^\d+]/g, "") ?? "";
  return t.length >= 6 ? `tel:${t}` : null;
}

export type PlanStopKey = { workspace_id: string; party_id: string; name: string; company?: string | null; area?: string | null; locked?: boolean; status?: PlanStop["status"] };

export function planKeys(plan: Plan): PlanStopKey[] {
  return plan.stops.map((s) => ({
    workspace_id: s.workspace_id, party_id: s.party.id, name: s.party.name, company: s.company.name, area: areaText(s.party),
    locked: s.visits.length > 0, status: s.status,
  }));
}

/** Add a stop at the end unless that party of that company is already on it. */
export function addStop<T extends { workspace_id: string; party_id: string }>(list: T[], s: T): { list: T[]; added: boolean } {
  if (list.some((x) => x.workspace_id === s.workspace_id && x.party_id === s.party_id)) return { list, added: false };
  return { list: [...list, s], added: true };
}

export function sameStops(a: { workspace_id: string; party_id: string }[], b: { workspace_id: string; party_id: string }[]): boolean {
  return a.length === b.length && a.every((x, i) => x.workspace_id === b[i]!.workspace_id && x.party_id === b[i]!.party_id);
}

/** PUT /visit-plans body. */
export function planPut(a: { date: string; personId: string | null; stops: { workspace_id: string; party_id: string }[]; notes: string; version: number | null }) {
  const body: Record<string, unknown> = {
    date: a.date,
    stops: a.stops.map((s) => ({ workspace_id: s.workspace_id, party_id: s.party_id })),
    notes: a.notes.trim() || null,
  };
  if (a.personId) body.person_id = a.personId;
  if (a.version != null) body.version = a.version;
  return body;
}

/** "Added 6; 2 already planned, 1 not one of this person's parties". */
export function loadedText(l: NonNullable<Plan["loaded"]>): string {
  const bits = [`Added ${l.added} ${l.added === 1 ? "party" : "parties"}`];
  if (l.already_planned) bits.push(`${l.already_planned} already planned`);
  if (l.not_in_scope) {
    const names = (l.not_in_scope_names ?? []).filter(Boolean);
    bits.push(`${l.not_in_scope} not among this person's parties${names.length ? ` (${names.slice(0, 8).join(", ")}${names.length > 8 ? `, and ${names.length - 8} more` : ""})` : ""}`);
  }
  if (l.archived) bits.push(`${l.archived} archived`);
  return bits.join("; ") + ".";
}

// ---------- reordering ----------

/** Move one item up (-1) or down (+1); the same list when it cannot move. */
export function moveItem<T>(list: T[], i: number, dir: -1 | 1): T[] {
  const j = i + dir;
  if (i < 0 || i >= list.length || j < 0 || j >= list.length) return list;
  const out = list.slice();
  [out[i], out[j]] = [out[j]!, out[i]!];
  return out;
}

/** What a screen reader hears after a move: "Hampi Tiles moved to 3 of 8". */
export function movedText(name: string, to: number, total: number): string {
  return `${name} moved to ${to + 1} of ${total}`;
}

// ---------- routes ----------

export type RouteForm = { workspace_id: string; name: string; days: Day[]; assigned_to: string; notes: string; stops: { party_id: string; name: string; area?: string | null }[] };

export function routeFormOf(r: Route): RouteForm {
  return {
    workspace_id: r.workspace_id, name: r.name, days: [...r.days], assigned_to: r.assigned_to?.id ?? "", notes: r.notes ?? "",
    stops: (r.stops ?? []).map((s) => ({ party_id: s.party_id, name: s.party.name, area: s.party.city })),
  };
}

export function routeProblems(f: RouteForm): { name?: string; notes?: string; stops?: string } {
  const out: { name?: string; notes?: string; stops?: string } = {};
  if (!f.name.trim()) out.name = "Give the route a name.";
  else if (f.name.trim().length > 120) out.name = "Keep the name under 120 characters.";
  if (f.notes.length > 2000) out.notes = "Keep the notes under 2000 characters.";
  if (f.stops.length > 300) out.stops = "A route holds at most 300 parties.";
  return out;
}

const sortDays = (d: Day[]) => DAYS.map((x) => x.id).filter((x) => d.includes(x));

export function routeCreate(f: RouteForm) {
  return {
    workspace_id: f.workspace_id, name: f.name.trim(), days: sortDays(f.days), assigned_to: f.assigned_to || null,
    notes: f.notes.trim() || null, stops: f.stops.map((s) => s.party_id),
  };
}

/** PATCH /routes/{id}: only the fields that changed, with the version the editor opened. */
export function routePatch(initial: RouteForm, f: RouteForm, version: number): Record<string, unknown> | null {
  const body: Record<string, unknown> = { version };
  if (f.name.trim() !== initial.name.trim()) body.name = f.name.trim();
  if (sortDays(f.days).join() !== sortDays(initial.days).join()) body.days = sortDays(f.days);
  if (f.assigned_to !== initial.assigned_to) body.assigned_to = f.assigned_to || null;
  if (f.notes.trim() !== initial.notes.trim()) body.notes = f.notes.trim() || null;
  const a = f.stops.map((s) => s.party_id);
  const b = initial.stops.map((s) => s.party_id);
  if (a.length !== b.length || a.some((x, i) => x !== b[i])) body.stops = a;
  return Object.keys(body).length > 1 ? body : null;
}

// ---------- errors ----------

/** Someone else changed it first (a 409 with "changed"). Nothing was saved. */
export function isClash(message: string | null | undefined): boolean {
  return !!message && /changed this|was changed|someone else changed/i.test(message);
}

const DENIED = /forbidden|not allowed|permission/i;

/** A refusal because of the role (403), told apart from a failure. Takes the error or its message. */
export function isDenied(e: unknown): boolean {
  if (typeof e === "string") return DENIED.test(e);
  const x = e as { status?: number; message?: string } | null;
  return x?.status === 403 || (typeof x?.message === "string" && DENIED.test(x.message));
}

/** The browser could not reach the server (as opposed to the server saying no). */
export function isNetwork(e: unknown, online = true): boolean {
  return (e as { code?: string } | null)?.code === "network" || !online;
}

// ---------- history ----------

const HISTORY: Record<string, string> = {
  "visit.checked_in": "Checked in",
  "visit.changed": "Changed",
  "visit.cancelled": "Cancelled",
};
const FIELD: Record<string, string> = { outcome: "outcome", note: "note", next_visit_on: "next visit", checked_out_at: "check-out" };

export function visitHistoryText(action: string, detail: Record<string, unknown> | null): string {
  const d = detail ?? {};
  const head = HISTORY[action] ?? action.replace(/^visit\./, "").replace(/_/g, " ");
  const bits: string[] = [];
  if (action === "visit.checked_in") {
    if (typeof d.location_status === "string") bits.push(LOCATION_TEXT[d.location_status as LocationStatus] ?? d.location_status);
    if (d.far === true) bits.push("far from shop");
    if (typeof d.outcome === "string") bits.push(outcomeLabel(d.outcome as Outcome));
  }
  if (action === "visit.changed" && Array.isArray(d.changed)) {
    const ch = (d.changed as unknown[]).filter((x): x is string => typeof x === "string").map((k) => FIELD[k] ?? k);
    if (ch.length) bits.push(ch.join(", "));
    if (Array.isArray(d.links_added) && d.links_added.length) bits.push(`${d.links_added.length} link${d.links_added.length === 1 ? "" : "s"} added`);
  } else if (action === "visit.changed" && Array.isArray(d.links_added) && d.links_added.length) {
    bits.push(`${d.links_added.length} link${d.links_added.length === 1 ? "" : "s"} added`);
  }
  if (action === "visit.cancelled" && typeof d.reason === "string") bits.push(d.reason);
  if (d.offline === true) bits.push(typeof d.written_at === "string" ? `written offline on ${dmyIso(d.written_at)}` : "written offline");
  return bits.length ? `${head}: ${bits.join(" · ")}` : head;
}

// ---------- where the section opens ----------

export type VsTab = "today" | "plans" | "routes" | "team";
export type VsView = { page: "tabs" } | { page: "route"; id: string | null };

/** Opened from elsewhere: a tab ("today", "plans", "routes", "team") or a route ("route:<id>", "route:new"). */
export function startOf(tab: string | null): { tab: VsTab; view: VsView } {
  if (tab?.startsWith("route:")) {
    const id = tab.slice(6);
    return { tab: "routes", view: { page: "route", id: id === "new" || !id ? null : id } };
  }
  const t = (["today", "plans", "routes", "team"].includes(tab ?? "") ? tab : "today") as VsTab;
  return { tab: t, view: { page: "tabs" } };
}

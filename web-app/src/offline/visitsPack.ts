// Field visits with no signal: the server's pack (GET /visits/offline-pack: today's and tomorrow's
// plan for me, my parties for unplanned visits), the visits made on this phone, and the outbox
// items for a check-in (POST /visits) and a later outcome change (PATCH /visits/{id}).
//
// The rules:
// - A check-in is saved at once, with its one location reading (or why there is none). Its outbox
//   item's ID is the visit's ID, so sending it twice still makes one visit.
// - An outcome change is a separate item that follows the visit's last unsent item, so it is
//   never sent before the check-in; it takes the visit's version from the server's answer to the
//   item it follows. With nothing unsent, it carries the latest version the phone knows.
// - Items in the outbox are never changed once saved (one may be on its way): a new change is
//   always a new item.
// Kept free of React and IndexedDB so it can be tested.

import type { LocationStatus, VisitLocation } from "./geo";
import { followers, indiaDate, OutboxData, OutboxItem, visitOf } from "./outbox";

export type Outcome = "order_taken" | "payment_collected" | "follow_up" | "no_order" | "shop_closed" | "not_met" | "other";
export const OUTCOMES: Outcome[] = ["order_taken", "payment_collected", "follow_up", "no_order", "shop_closed", "not_met", "other"];
export const OUTCOME_WORD: Record<Outcome, string> = {
  order_taken: "Order taken",
  payment_collected: "Payment collected",
  follow_up: "Follow up",
  no_order: "No order",
  shop_closed: "Shop closed",
  not_met: "Not met",
  other: "Other",
};
export const outcomeWord = (o: string | null | undefined) => (o ? OUTCOME_WORD[o as Outcome] ?? o : "No outcome yet");

export type PackVisit = {
  id: string; workspace_id: string; party: { id: string; name: string }; plan_stop_id: string | null;
  checked_in_at: number; location_status: LocationStatus; outcome: string | null; note: string | null; next_visit_on: string | null;
  status: "ok" | "cancelled"; version: number; far?: boolean | null;
  /** Shown to others only; never changes what the phone does with the person's own visits. */
  times_hidden?: boolean; recorded_late?: boolean;
};
export type PackStop = {
  id: string; position: number; status: "planned" | "visited" | "skipped"; skip_reason: string | null;
  route: { id: string; name: string | null } | null; workspace_id: string; company: { id: string; name: string | null };
  party: { id: string; name: string; address: string | null; city: string | null; phone: string | null; archived?: boolean };
  location_set: boolean; balance_receivable_paise: number | null; pending_orders: number | null;
  last_visit: { at: number; date: string; outcome: string | null; person?: { id: string; name: string | null } } | null;
  visits: PackVisit[];
};
export type PackPlan = {
  id: string | null; date: string; notes: string | null; version: number | null; stops: PackStop[]; hidden_stops?: number;
  progress: { visited: number; skipped: number; planned: number; total: number };
};
export type PackVisitParty = { id: string; name: string; city: string | null; address: string | null; phone: string | null; location_set: boolean };
export type VisitsPack = {
  generated_at: number; today: string; tomorrow: string; me: { id: string; name: string | null } | null;
  /** can_record: the person may record visits in that company (false: look only). */
  plans: PackPlan[]; companies: { id: string; name: string; can_record?: boolean; parties: PackVisitParty[] }[];
  routes: { id: string; workspace_id: string; name: string; days: string[]; party_ids: string[] }[];
  outcomes?: string[]; far_m?: number;
  /** Added on the phone: when it was saved, the company it was fetched through, and whether the
   *  person may edit visits there (routes.edit), which allows changes after the visit's day. */
  made_at: number; workspace_id: string; can_edit_visits?: boolean;
};

/** A visit made on this phone, as the person last left it (shown until the pack has it). */
export type LocalVisit = {
  id: string; workspace_id: string; company: string | null; party: { id: string; name: string }; plan_stop_id: string | null;
  checked_in_at: number; location_status: LocationStatus; accuracy_m: number | null;
  outcome: string | null; note: string | null; next_visit_on: string | null;
};

export type VisitData = OutboxData & { my_visits?: LocalVisit[] };

/** Fetch the pack again: none yet, another company, older than `maxAgeMs`, or a new day began. */
export function visitsPackDue(cur: Pick<VisitsPack, "workspace_id" | "made_at" | "today"> | null | undefined, workspaceId: string, now: number, maxAgeMs: number): boolean {
  return !cur || cur.workspace_id !== workspaceId || now - cur.made_at > maxAgeMs || cur.today < indiaDate(now);
}

/** The plan for the phone's day today (the pack carries today's and tomorrow's). `stale` when
 *  the pack was made on another day. */
export function planFor(pack: VisitsPack, now: number): { plan: PackPlan | null; day: string; stale: boolean } {
  const day = indiaDate(now);
  return { plan: pack.plans.find((p) => p.date === day) ?? null, day, stale: pack.today !== day };
}

/** One visit as the screen shows it: the phone's own record when it still has unsent work, else
 *  the server's (from the pack), whichever is known. */
export type ShownVisit = LocalVisit & {
  pending: boolean; version: number | null;
  /** The server refused this check-in (it waits in the outbox for the person); not a visit yet. */
  refused?: string | null;
};

/** Check-ins the server refused, by visit ID, with its reason. */
function refusedCheckIns(d: OutboxData): Map<string, string> {
  return new Map(d.outbox.filter((x) => x.type === "visit" && x.error).map((x) => [x.id, x.error!]));
}

/** The visits of the day: the pack's (not cancelled) and this phone's, one entry per visit. */
export function dayVisits(pack: VisitsPack | null, d: VisitData, day: string): ShownVisit[] {
  const out = new Map<string, ShownVisit>();
  const pendingIds = new Set(d.outbox.map(visitOf).filter((x): x is string => !!x));
  const refused = refusedCheckIns(d);
  for (const plan of pack?.plans ?? []) {
    if (plan.date !== day) continue;
    for (const s of plan.stops) {
      for (const v of s.visits) {
        if (v.status !== "ok") continue;
        out.set(v.id, {
          id: v.id, workspace_id: v.workspace_id, company: s.company.name, party: v.party, plan_stop_id: v.plan_stop_id, checked_in_at: v.checked_in_at,
          location_status: v.location_status, accuracy_m: null, outcome: v.outcome, note: v.note, next_visit_on: v.next_visit_on,
          pending: false, version: Math.max(v.version, d.visit_versions?.[v.id] ?? 0),
        });
      }
    }
  }
  for (const v of d.my_visits ?? []) {
    if (indiaDate(v.checked_in_at) !== day) continue;
    const server = out.get(v.id);
    const pending = pendingIds.has(v.id);
    if (server && !pending) continue;
    out.set(v.id, { ...v, pending, version: Math.max(server?.version ?? 0, d.visit_versions?.[v.id] ?? 0) || null, refused: server ? null : refused.get(v.id) ?? null });
  }
  return [...out.values()].sort((a, b) => a.checked_in_at - b.checked_in_at);
}

/** Visits made on this phone on the days before `day` (kept for a few days, see prunedVisits),
 *  newest first, as the screen shows them. */
export function earlierVisits(d: VisitData, day: string): ShownVisit[] {
  const pendingIds = new Set(d.outbox.map(visitOf).filter((x): x is string => !!x));
  const refused = refusedCheckIns(d);
  return (d.my_visits ?? [])
    .filter((v) => indiaDate(v.checked_in_at) < day)
    .map((v) => ({ ...v, pending: pendingIds.has(v.id), version: d.visit_versions?.[v.id] ?? null, refused: refused.get(v.id) ?? null }))
    .sort((a, b) => b.checked_in_at - a.checked_in_at);
}

/** Visited, skipped and still planned, counting visits made on this phone that the server accepted
 *  or that still wait to be sent; a check-in the server refused does not count. */
export function progress(plan: PackPlan | null, visits: ShownVisit[]): { visited: number; skipped: number; total: number } {
  if (!plan) return { visited: 0, skipped: 0, total: 0 };
  const done = new Set(visits.filter((v) => !v.refused).map((v) => v.plan_stop_id).filter(Boolean));
  let visited = 0;
  let skipped = 0;
  for (const s of plan.stops) {
    if (s.status === "visited" || done.has(s.id)) visited++;
    else if (s.status === "skipped") skipped++;
  }
  return { visited, skipped, total: plan.stops.length };
}

/** The server lets a person change their own visit only on the visit's day (India). */
export function changeableToday(checkedInAt: number, now: number): boolean {
  return indiaDate(checkedInAt) === indiaDate(now);
}

/** An offline change counts on the phone's day only within this many days after the visit's day. */
export const OFFLINE_EDIT_DAYS = 3;

/** Whole India days from the visit's day to today's. */
export function daysAfterVisit(checkedInAt: number, now: number): number {
  return Math.round((Date.parse(indiaDate(now)) - Date.parse(indiaDate(checkedInAt))) / 86_400_000);
}

/** Can an outcome change be saved offline now, and if not, why. The server takes an offline change
 *  written on the visit's day; from the next day up to 3 days after, only from someone who may edit
 *  visits (routes.edit); later than that, not offline at all. Companies that cannot record visits
 *  take no changes. */
export function changeOffline(v: Pick<LocalVisit, "checked_in_at" | "workspace_id">, now: number, pack: Pick<VisitsPack, "companies" | "workspace_id" | "can_edit_visits"> | null): { ok: true } | { ok: false; why: string } {
  if (pack?.companies.find((c) => c.id === v.workspace_id)?.can_record === false) return { ok: false, why: "Your role cannot record visits in this company." };
  const days = daysAfterVisit(v.checked_in_at, now);
  if (days <= 0) return { ok: true };
  if (days > OFFLINE_EDIT_DAYS) return { ok: false, why: `More than ${OFFLINE_EDIT_DAYS} days after the visit: change it in Vahikosha when online, or ask your manager.` };
  if (pack?.can_edit_visits && pack.workspace_id === v.workspace_id) return { ok: true };
  return { ok: false, why: "Your own visit's outcome can be changed only on the day of the visit. Ask your manager to change it." };
}

/** May the person check in at parties of this company (unknown, from an older pack: yes)? */
export function canRecord(pack: Pick<VisitsPack, "companies">, workspaceId: string): boolean {
  return pack.companies.find((c) => c.id === workspaceId)?.can_record !== false;
}

export type CheckIn = {
  id: string; workspace_id: string; company: string | null; party: { id: string; name: string }; plan_stop_id: string | null;
  location: VisitLocation | null; location_status: LocationStatus;
};

/** Save a check-in: the visit on the phone, and its item in the outbox (POST /visits). The check-in
 *  time and the day it was written are the moment it was saved. */
export function withCheckIn(d: VisitData, c: CheckIn, now: number): VisitData {
  if (d.outbox.some((x) => x.id === c.id) || d.my_visits?.some((v) => v.id === c.id)) return d; // the same check-in, saved once
  const body: Record<string, unknown> = {
    workspace_id: c.workspace_id, party_id: c.party.id, plan_stop_id: c.plan_stop_id, checked_in_at: now, written_at: indiaDate(now),
    location_status: c.location_status,
  };
  if (c.location_status === "ok" && c.location) body.location = c.location;
  const item: OutboxItem = { id: c.id, type: "visit", workspace_id: c.workspace_id, party: c.party, created_at: now, body, summary: c.plan_stop_id ? "Planned visit" : "Unplanned visit" };
  const visit: LocalVisit = {
    id: c.id, workspace_id: c.workspace_id, company: c.company, party: c.party, plan_stop_id: c.plan_stop_id, checked_in_at: now,
    location_status: c.location_status, accuracy_m: c.location_status === "ok" ? c.location?.accuracy_m ?? null : null,
    outcome: null, note: null, next_visit_on: null,
  };
  return { ...d, outbox: [...d.outbox, item], my_visits: [...(d.my_visits ?? []), visit] };
}

export type OutcomeChange = { outcome: string | null; note: string | null; next_visit_on: string | null };

/** The visit's last unsent item (the one a new change must follow), if any. */
export function lastItemOf(d: OutboxData, visitId: string): OutboxItem | null {
  const mine = d.outbox.filter((x) => visitOf(x) === visitId);
  return mine.sort((a, b) => b.created_at - a.created_at || (a.id < b.id ? 1 : -1))[0] ?? null;
}

/** Save an outcome change: a new item (PATCH /visits/{id}) after the visit's last unsent item;
 *  with none, it carries the latest version known. Run inside the store's one-at-a-time update, so
 *  the item it follows, or the version, is read at the same moment it is saved. */
export function withOutcomeChange(d: VisitData, v: LocalVisit, change: OutcomeChange, opts: { id: string; now: number; knownVersion?: number | null }): VisitData {
  const tail = lastItemOf(d, v.id);
  const createdAt = tail ? Math.max(opts.now, tail.created_at + 1) : opts.now;
  const body: Record<string, unknown> = { outcome: change.outcome, note: change.note, next_visit_on: change.next_visit_on, written_at: indiaDate(opts.now) };
  if (!tail) {
    const known = Math.max(opts.knownVersion ?? 0, d.visit_versions?.[v.id] ?? 0);
    if (known > 0) body.version = known;
  }
  const item: OutboxItem = {
    id: opts.id, type: "visit_change", workspace_id: v.workspace_id, visit_id: v.id, party: v.party, created_at: createdAt, body,
    after: tail?.id, summary: outcomeWord(change.outcome),
    draft: { before: { outcome: v.outcome, note: v.note, next_visit_on: v.next_visit_on } },
  };
  // The phone keeps its own copy of the visit until the change reaches the server.
  const mine = d.my_visits ?? [];
  const local = mine.find((x) => x.id === v.id);
  const { pending: _p, version: _v, refused: _r, ...base } = v as ShownVisit;
  const my_visits = local ? mine.map((x) => (x.id === v.id ? { ...x, ...change } : x)) : [...mine, { ...base, ...change }];
  return { ...d, outbox: [...d.outbox, item], my_visits };
}

/** Remove an unsent item and everything that follows it; the visit on the phone goes back to how
 *  it was before (a check-in that never reached the server goes altogether). */
export function withoutVisitItems(d: VisitData, id: string): VisitData {
  const gone = followers(d.outbox, id);
  const first = d.outbox.find((x) => x.id === id);
  let my_visits = d.my_visits ?? [];
  if (first?.type === "visit") my_visits = my_visits.filter((v) => v.id !== first.id);
  else if (first?.type === "visit_change") {
    const before = (first.draft as { before?: OutcomeChange } | undefined)?.before;
    if (before) my_visits = my_visits.map((v) => (v.id === first.visit_id ? { ...v, ...before } : v));
  }
  return { ...d, outbox: d.outbox.filter((x) => !gone.includes(x.id)), my_visits };
}

/** When a new pack is saved: keep the phone's visits that still have unsent work or are from the
 *  last few days (they may still be changed offline); forget older ones (the server has them) and
 *  their versions. */
export function prunedVisits(d: VisitData, pack: Pick<VisitsPack, "today">): Pick<VisitData, "my_visits" | "visit_versions"> {
  const pendingIds = new Set(d.outbox.map(visitOf).filter((x): x is string => !!x));
  const from = indiaDate(Date.parse(pack.today) - OFFLINE_EDIT_DAYS * 86_400_000);
  const my_visits = (d.my_visits ?? []).filter((v) => pendingIds.has(v.id) || indiaDate(v.checked_in_at) >= from);
  const keep = new Set([...my_visits.map((v) => v.id), ...pendingIds]);
  const visit_versions = Object.fromEntries(Object.entries(d.visit_versions ?? {}).filter(([id]) => keep.has(id)));
  return { my_visits, visit_versions };
}

// Shapes of the Routes & Visits API (server/crates/vk-server/src/api/routes.rs).
// Money is paise. Times are milliseconds; dates are India dates (YYYY-MM-DD). Nothing here
// writes to Tally.

export type Outcome = "order_taken" | "payment_collected" | "follow_up" | "no_order" | "shop_closed" | "not_met" | "other";
export type LocationStatus = "ok" | "denied" | "unavailable" | "timeout";
export type Day = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";
export type LinkKind = "order" | "money" | "followup";
export type Ref = { id: string; name: string | null };
export type Location = { lat: number; lng: number; accuracy_m: number };

export type VisitLink = { kind: LinkKind; target_id: string };

export type Visit = {
  id: string; workspace_id: string; company: Ref; party: { id: string; name: string }; person: Ref; plan_stop_id: string | null;
  /** Times are shown only to the visit's person and managers; null (times_hidden) for others. */
  checked_in_at: number | null; checked_out_at: number | null; visit_date: string; times_hidden?: boolean; written_at: string | null;
  /** Reached the server on a later day than it was written (offline). */
  recorded_late?: boolean;
  location_status: LocationStatus;
  /** Only for the visit's person and managers; null for everyone else (see location_hidden). */
  location: (Location & { accuracy_m: number | null }) | null;
  location_hidden: boolean;
  distance_m: number | null;
  /** More than far_m from the party's saved location; null when either location is missing. */
  far: boolean | null;
  outcome: Outcome | null; note: string | null; next_visit_on: string | null; links: VisitLink[];
  status: "ok" | "cancelled"; cancel_reason: string | null; cancelled_at: number | null; cancelled_by: Ref | null;
  offline: boolean; attachments: unknown[];
  /** Phase 5d: active photos; null without attachments.view in the visit's company. */
  attachments_count?: number | null;
  created_at: number | null; updated_at: number | null; updated_by: Ref | null; version: number;
  can: { edit: boolean; cancel: boolean; set_party_location: boolean };
  history?: { action: string; at: number; by: string | null; detail: Record<string, unknown> }[];
};

export type LastVisit = { at: number | null; date: string; outcome: Outcome | null; person?: Ref | null } | null;

export type PlanStop = {
  id: string; position: number; status: "planned" | "visited" | "skipped"; skip_reason: string | null; route: Ref | null;
  workspace_id: string; company: Ref;
  party: { id: string; name: string; address: string | null; city: string | null; phone: string | null; archived: boolean };
  location_set: boolean;
  /** Owed to us, when the viewer may see receivables there; else null. */
  balance_receivable_paise: number | null;
  pending_orders: number | null;
  last_visit: LastVisit;
  visits: Visit[];
};

export type Plan = {
  id: string | null; date: string; person: Ref; notes: string | null; version: number | null; updated_at: number | null; updated_by: Ref | null;
  stops: PlanStop[]; hidden_stops: number;
  progress: { visited: number; skipped: number; planned: number; total: number };
  can: { edit: boolean }; today: string;
  loaded?: { added: number; already_planned: number; not_in_scope: number; archived: number; /** Names of the parties left out, when the server sends them. */ not_in_scope_names?: string[] };
};

export type RouteStop = {
  party_id: string; position: number;
  party: { id: string; name: string; city: string | null; phone: string | null; archived: boolean };
  location_set: boolean;
};

export type Route = {
  id: string; workspace_id: string; company: Ref; name: string; days: Day[]; assigned_to: Ref | null; notes: string | null;
  archived: boolean; archived_at: number | null; stops_count: number; hidden_stops: number; updated_at: number; version: number;
  can: { edit: boolean; archive: boolean; assign: boolean };
  stops?: RouteStop[]; created_at?: number; created_by?: Ref | null; updated_by?: Ref | null;
};
export type RouteList = { routes: Route[]; can_create: boolean };

export type VisitList = { visits: Visit[]; from?: string | null; to?: string | null; truncated: boolean; can_see_team: boolean; far_m: number };

export type PartyVisits = {
  /** version: the party's, sent back with "Set shop location" so it never overwrites a change unseen. */
  party: { id: string; name: string; location: { lat: number; lng: number; set_at: number | null; set_by: Ref | null } | null; version: number };
  last_visit: LastVisit;
  visits: Visit[];
  /** routes.view covering the party: without it the tab shows only the saved location. */
  can_see_visits?: boolean;
  can_set_location: boolean;
  far_m: number;
};

/** POST /visits body. The phone makes the ID, so sending it again stores one visit. */
export type VisitInput = {
  id: string; workspace_id: string; party_id: string; plan_stop_id: string | null; checked_in_at: number;
  location: Location | null; location_status: LocationStatus; offline: boolean; written_at?: string;
  outcome?: Outcome | null; note?: string | null; next_visit_on?: string | null; links?: VisitLink[];
};

export type Person = { id: string; name: string; role_code?: string; role?: string };

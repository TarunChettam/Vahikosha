// Small pieces the visit screens share: outcome and "far" chips, the plain map link, the load
// error that tells a missing permission apart from a failure, the connection and staleness notes,
// outcome chips as one radio group, and the people of a company.

import { useEffect, useId, useState } from "react";
import { Badge, Banner, Button, Icon, Select } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import type { Lists } from "../money/shared";
import { OUTCOMES, farChip, isDenied, isStale, osmLink, outcomeLabel, outcomeTone, timeText } from "./logic";
import type { Outcome, Person, Visit } from "./types";

export { useOnline } from "../dispatch/shared";

export function OutcomeBadge({ o }: { o: Outcome | null | undefined }) {
  return o ? <Badge tone={outcomeTone(o)}>{outcomeLabel(o)}</Badge> : <Badge>No outcome yet</Badge>;
}

export function FarChip({ v }: { v: Pick<Visit, "far" | "distance_m"> }) {
  const c = farChip(v);
  return c ? <Badge tone="warning">{c.label}</Badge> : null;
}

/** A plain link to OpenStreetMap; shown only when the coordinates were given to this viewer. */
export function MapLink({ loc, label = "Map" }: { loc: { lat: number; lng: number } | null | undefined; label?: string }) {
  const href = osmLink(loc);
  if (!href) return null;
  return (
    <a className="link-btn" href={href} target="_blank" rel="noopener noreferrer">
      {label}<span className="sr-only"> (opens OpenStreetMap in a new tab)</span>
    </a>
  );
}

/** A load error: "your role cannot" for a 403, otherwise the message with Try again. */
export function LoadError({ what, error, onRetry }: { what: string; error: string; onRetry: () => void }) {
  if (isDenied(error)) {
    return <Banner tone="warning" title={`Your role cannot open ${what}`}>Ask your Owner if you need Routes & Visits access in this company.</Banner>;
  }
  const missing = /not found/i.test(error);
  return (
    <Banner tone="danger" title={`Could not load ${what}`} action={<Button size="sm" icon="refresh" onClick={onRetry}>Try again</Button>}>
      {missing ? "It does not exist or your role cannot see it." : error}
    </Banner>
  );
}

export function OfflineNote({ field }: { field?: boolean }) {
  return (
    <Banner tone="warning" title="No connection">
      {field
        ? "This screen needs Vahikosha. To record a visit with no signal, use Work offline at the top of the screen; it is sent when you are back."
        : "Changes here need Vahikosha. Nothing on this screen is kept offline; try again when you are back."}
    </Banner>
  );
}

/** "Loaded at 10:02" and, once it is old, a note to refresh. */
export function LoadedNote({ at, onRefresh, busy }: { at: number | null; onRefresh: () => void; busy?: boolean }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(t);
  }, []);
  if (!at) return null;
  const stale = isStale(at, now);
  return (
    <p className={`vs-loaded ${stale ? "vs-loaded-stale" : ""}`}>
      {stale ? <Icon name="stale-data" size={16} /> : null}
      <span>{stale ? `Loaded at ${timeText(at)}. Others may have changed it since.` : `Loaded at ${timeText(at)}`}</span>
      <Button size="sm" variant="ghost" icon="refresh" busy={busy} onClick={onRefresh}>Refresh</Button>
    </p>
  );
}

/** Outcome chips: one choice, as a radio group (arrow keys move between them). */
export function OutcomeChips({ value, onChange, label = "Outcome" }: { value: Outcome | ""; onChange: (o: Outcome) => void; label?: string }) {
  const name = useId();
  return (
    <fieldset className="vs-chips">
      <legend className="field-label">{label}</legend>
      <div className="vs-chip-row">
        {OUTCOMES.map((o) => (
          <label key={o.id} className={`vs-chip ${value === o.id ? "vs-chip-on" : ""}`}>
            <input type="radio" name={name} value={o.id} checked={value === o.id} onChange={() => onChange(o.id)} />
            <span>{o.label}</span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

/** Active people of a company (from the party lists; needs parties.view). */
export function usePeople(ws: string | null) {
  const l = useLoad<Lists>(ws ? `/w/${ws}/party-lists` : null);
  return { people: (l.data?.people ?? null) as Person[] | null, error: l.error };
}

export function PersonSelect({ id, ws, value, onChange, emptyLabel, me }: { id: string; ws: string; value: string; onChange: (v: string) => void; emptyLabel: string; me?: { id: string; name: string } }) {
  const { people, error } = usePeople(ws);
  // With "me" as the empty choice, the person is not listed a second time.
  const list = (people ?? []).filter((p) => !me || p.id !== me.id);
  const known = !value || list.some((p) => p.id === value);
  return (
    <Select id={id} value={value} onChange={(e) => onChange(e.target.value)} disabled={!people && !error && !me}>
      <option value="">{me || people ? emptyLabel : error ? "Could not load people" : "Loading…"}</option>
      {!known ? <option value={value}>Current person</option> : null}
      {list.map((p) => <option key={p.id} value={p.id}>{p.name}{p.role ? ` · ${p.role}` : ""}</option>)}
    </Select>
  );
}

/** The company picker, shown only when the organisation has more than one. */
export function CompanySelect({ id, value, onChange, ariaLabel }: { id?: string; value: string; onChange: (v: string) => void; ariaLabel?: string }) {
  const s = useSession();
  if (s.sameOrg.length < 2) return null;
  return (
    <Select id={id} aria-label={ariaLabel} value={value} onChange={(e) => onChange(e.target.value)}>
      {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
    </Select>
  );
}

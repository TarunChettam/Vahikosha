// Team visits: who visited which party, when, with what outcome, and whether it was far from the
// shop's saved location. Coordinates appear only to the visit's person and to managers, as a
// plain OpenStreetMap link: no map is embedded and no outside script is loaded.

import { useEffect, useMemo, useRef, useState } from "react";
import { Badge, Banner, EmptyState, Field, Loading, Select, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { todayIso } from "../money/shared";
import { OUTCOMES, LOCATION_TEXT, addDays, distanceText, dmyIso } from "./logic";
import { FarChip, LateChip, VisitTime, LoadError, LoadedNote, MapLink, OutcomeBadge } from "./shared";
import { FilesBadge } from "../attachments/Attachments";
import type { Outcome, Visit, VisitList } from "./types";
import { VisitDialog } from "./VisitSheet";

export function Team() {
  const s = useSession();
  const today = todayIso();
  const [from, setFrom] = useState(addDays(today, -6));
  const [to, setTo] = useState(today);
  const [person, setPerson] = useState("");
  const [outcome, setOutcome] = useState<Outcome | "">("");
  const [co, setCo] = useState("");
  const [status, setStatus] = useState<"ok" | "cancelled" | "all">("ok");
  const [farOnly, setFarOnly] = useState(false);
  const [open, setOpen] = useState<string | null>(null);
  const qs = new URLSearchParams();
  if (from) qs.set("from", from);
  if (to) qs.set("to", to);
  if (person) qs.set("person_id", person);
  if (outcome) qs.set("outcome", outcome);
  if (co) qs.set("workspace_id", co);
  if (status !== "ok") qs.set("status", status);
  const bad = !!from && !!to && from > to;
  const list = useLoad<VisitList>(bad ? null : s.ws(`/visits?${qs}`));
  const [at, setAt] = useState<number | null>(null);
  useEffect(() => {
    if (list.data) setAt(Date.now());
  }, [list.data]);
  // People to filter by: everyone seen in the visits loaded so far (the server decides whose
  // visits show), kept while filtering so the list does not shrink to the one chosen.
  const seen = useRef(new Map<string, string>());
  const people = useMemo(() => {
    for (const v of list.data?.visits ?? []) if (v.person.id) seen.current.set(v.person.id, v.person.name ?? "—");
    return [...seen.current.entries()].sort((a, b) => a[1].localeCompare(b[1]));
  }, [list.data]);
  const rows = (list.data?.visits ?? []).filter((v) => !farOnly || v.far === true);
  const many = s.sameOrg.length > 1;
  const update = (v: Visit) => list.setData((d) => (d ? { ...d, visits: d.visits.map((x) => (x.id === v.id ? v : x)) } : d));

  return (
    <div className="form">
      <div className="vs-filters">
        <Field label="From" error={bad ? "From is after To." : null}>{(p) => <TextInput {...p} type="date" value={from} max={today} onChange={(e) => setFrom(e.target.value)} />}</Field>
        <Field label="To">{(p) => <TextInput {...p} type="date" value={to} onChange={(e) => setTo(e.target.value)} />}</Field>
        <Field label="Person">
          {(p) => (
            <Select {...p} value={person} onChange={(e) => setPerson(e.target.value)}>
              <option value="">Everyone</option>
              {person && !people.some(([id]) => id === person) ? <option value={person}>Chosen person</option> : null}
              {people.map(([id, name]) => <option key={id} value={id}>{id === s.me.user.id ? `${name} (me)` : name}</option>)}
            </Select>
          )}
        </Field>
        <Field label="Outcome">
          {(p) => (
            <Select {...p} value={outcome} onChange={(e) => setOutcome(e.target.value as Outcome | "")}>
              <option value="">Any outcome</option>
              {OUTCOMES.map((o) => <option key={o.id} value={o.id}>{o.label}</option>)}
            </Select>
          )}
        </Field>
        {many ? (
          <Field label="Company">
            {(p) => (
              <Select {...p} value={co} onChange={(e) => setCo(e.target.value)}>
                <option value="">All companies</option>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            )}
          </Field>
        ) : null}
        <Field label="Show">
          {(p) => (
            <Select {...p} value={status} onChange={(e) => setStatus(e.target.value as typeof status)}>
              <option value="ok">Visits</option>
              <option value="cancelled">Cancelled visits</option>
              <option value="all">Both</option>
            </Select>
          )}
        </Field>
        <label className="check"><input type="checkbox" checked={farOnly} onChange={(e) => setFarOnly(e.target.checked)} /> <span>Only far from shop</span></label>
      </div>
      {list.data && !list.data.can_see_team ? <Banner tone="info">Your role shows only your own visits.</Banner> : null}
      {list.data?.truncated ? <Banner tone="warning" title="Only the latest 500 visits are shown">Choose fewer days or a person to see the rest.</Banner> : null}
      {bad ? null : list.error && !list.data ? <LoadError what="visits" error={list.error} onRetry={() => void list.reload()} />
        : !list.data ? <Loading label="Loading visits" />
        : (
          <>
            <LoadedNote at={at} busy={list.loading} onRefresh={() => void list.reload()} />
            {!rows.length ? (
              <EmptyState icon="visit" title="No visits in these days">
                <p>{farOnly ? "No visit was far from the shop's saved location." : `Visits from ${dmyIso(from)} to ${dmyIso(to)} appear here once checked in.`}</p>
              </EmptyState>
            ) : (
              <>
                <div className="table-wrap sales-table">
                  <table className="table table-compact">
                    <thead><tr><th>When</th><th>Person</th><th>Party</th><th>Outcome</th><th>Where</th><th className="num">Distance</th><th><span className="sr-only">Map</span></th></tr></thead>
                    <tbody>
                      {rows.map((v) => (
                        <tr key={v.id}>
                          <td className="nowrap"><button type="button" className="link-btn" onClick={() => setOpen(v.id)}>{dmyIso(v.visit_date)} <VisitTime v={v} /></button></td>
                          <td>{v.person.name ?? "—"}</td>
                          <td><span className="cell-main">{v.party.name}</span>{many ? <span className="cell-sub"> · {v.company.name}</span> : null}</td>
                          <td><span className="badge-stack">{v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" />{v.offline ? <Badge tone="info">Offline</Badge> : null}</span></td>
                          <td><span className="badge-stack"><FarChip v={v} /><LateChip v={v} />{v.location_status !== "ok" ? <span className="cell-sub">{LOCATION_TEXT[v.location_status]}</span> : v.location?.accuracy_m != null ? <span className="cell-sub">within {distanceText(v.location.accuracy_m)}</span> : null}</span></td>
                          <td className="num">{v.distance_m != null ? distanceText(v.distance_m) : "—"}</td>
                          <td><MapLink loc={v.location} /></td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
                <ul className="sales-cards">
                  {rows.map((v) => (
                    <li key={v.id} className="tr-card">
                      <div className="sales-card-top"><span className="cell-main">{v.party.name}</span><span className="cell-sub">{dmyIso(v.visit_date)} <VisitTime v={v} /></span></div>
                      <span className="cell-sub">{[v.person.name, many ? v.company.name : null].filter(Boolean).join(" · ")}</span>
                      <span className="badge-stack">{v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" /><FarChip v={v} /><LateChip v={v} />{v.location_status !== "ok" ? <span className="cell-sub">{LOCATION_TEXT[v.location_status]}</span> : null}</span>
                      <div className="vs-stop-actions">
                        <button type="button" className="link-btn" onClick={() => setOpen(v.id)}>Details</button>
                        <MapLink loc={v.location} />
                      </div>
                    </li>
                  ))}
                </ul>
                <p className="muted">{rows.length} visit{rows.length === 1 ? "" : "s"}</p>
              </>
            )}
          </>
        )}
      {open ? <VisitDialog id={open} onClose={() => setOpen(null)} onChanged={update} /> : null}
    </div>
  );
}

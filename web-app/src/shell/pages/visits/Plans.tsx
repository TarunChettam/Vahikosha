// Visit plans: one person's visits for one day, across the organisation's companies. Load a beat
// (its parties go after the stops already planned) or add parties one by one, put them in order,
// and save. The plan keeps the version it was opened at; a save never overwrites a change made
// meanwhile. A stop with a visit stays on the plan.

import { useEffect, useMemo, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Field, Loading, Select, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { PartyPicker } from "../money/Entries";
import { todayIso, type PartyRef } from "../money/shared";
import {
  addDays, addStop, daysText, dmyIso, isClash, loadedText, moveItem, planKeys, planPut, progressText, sameStops, weekdayOf, type PlanStopKey,
} from "./logic";
import { OrderedStops } from "./OrderedStops";
import { CompanySelect, LoadError, LoadedNote, PersonSelect } from "./shared";
import type { Plan, RouteList } from "./types";

export function Plans({ online }: { online: boolean }) {
  const s = useSession();
  const manager = s.can("routes", "assign");
  const [date, setDate] = useState(todayIso());
  const [person, setPerson] = useState("");
  const path = s.ws(`/visit-plans?date=${encodeURIComponent(date)}${person ? `&person_id=${encodeURIComponent(person)}` : ""}`);
  const plan = useLoad<Plan>(/^\d{4}-\d{2}-\d{2}$/.test(date) ? path : null);
  const routes = useLoad<RouteList>(s.ws("/routes"));
  // What the person opened, and their changes to it (saved together with Save plan).
  const [opened, setOpened] = useState<{ plan: Plan; at: number } | null>(null);
  const [stops, setStops] = useState<PlanStopKey[]>([]);
  const [notes, setNotes] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clash, setClash] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [co, setCo] = useState(s.workspaceId);
  const [adding, setAdding] = useState<PartyRef | null>(null);

  useEffect(() => {
    if (!plan.data) return;
    setOpened({ plan: plan.data, at: Date.now() });
    setStops(planKeys(plan.data));
    setNotes(plan.data.notes ?? "");
    setClash(false);
    setError(null);
  }, [plan.data]);
  useEffect(() => setNote(null), [date, person]);

  const initialStops = useMemo(() => (opened ? planKeys(opened.plan) : []), [opened]);
  const dirty = !!opened && (!sameStops(stops, initialStops) || notes.trim() !== (opened.plan.notes ?? "").trim());
  const canEdit = !!opened?.plan.can.edit && online;
  const day = weekdayOf(date);
  const live = (routes.data?.routes ?? []).filter((r) => !r.archived);
  const forDay = live.filter((r) => day && r.days.includes(day));
  const others = live.filter((r) => !forDay.includes(r));

  const change = (f: () => boolean) => {
    if (dirty && !window.confirm("Leave this plan without saving? Your changes to it will be lost.")) return;
    f();
  };

  function add(p: PartyRef | null) {
    setAdding(null);
    if (!p) return;
    const r = addStop(stops, { workspace_id: co, party_id: p.id, name: p.name, company: s.sameOrg.find((w) => w.id === co)?.name ?? null });
    setStops(r.list);
    setNote(r.added ? `${p.name} added at the end. Save the plan to keep it.` : `${p.name} is already on this plan.`);
  }

  async function save() {
    if (!opened) return;
    setBusy("save");
    setError(null);
    try {
      const out = await bridge.api<Plan>("PUT", s.ws("/visit-plans"), planPut({ date, personId: person || null, stops, notes, version: opened.plan.version }));
      plan.setData(out);
      setNote("Plan saved.");
    } catch (e) {
      const m = (e as Error).message;
      setError(m);
      if (isClash(m)) setClash(true);
    } finally {
      setBusy(null);
    }
  }

  async function loadBeat(routeId: string) {
    if (!opened || !routeId) return;
    setBusy("load");
    setError(null);
    try {
      const out = await bridge.api<Plan>("POST", s.ws("/visit-plans/load-route"), { date, person_id: person || undefined, route_id: routeId, version: opened.plan.version ?? undefined });
      plan.setData(out);
      setNote(out.loaded ? loadedText(out.loaded) : "Beat loaded.");
    } catch (e) {
      const m = (e as Error).message;
      setError(m);
      if (isClash(m)) setClash(true);
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="form">
      <div className="vs-filters">
        <Field label="Day">{(p) => <TextInput {...p} type="date" value={date} min={addDays(todayIso(), -365)} max={addDays(todayIso(), 365)} onChange={(e) => { const v = e.target.value; change(() => (setDate(v), true)); }} />}</Field>
        {manager ? (
          <Field label="Person">{(p) => <PersonSelect id={p.id} ws={s.workspaceId} value={person} me={{ id: s.me.user.id, name: s.me.user.display_name }} emptyLabel={`Me (${s.me.user.display_name})`} onChange={(v) => change(() => (setPerson(v === s.me.user.id ? "" : v), true))} />}</Field>
        ) : null}
      </div>

      {plan.error && !plan.data ? <LoadError what="this plan" error={plan.error} onRetry={() => void plan.reload()} />
        : !opened ? <Loading label="Opening the plan" />
        : (
          <>
            <div className="toolbar">
              <div>
                <p className="cell-main">{opened.plan.person.name ?? "—"} · {dmyIso(opened.plan.date)}{opened.plan.date === opened.plan.today ? " (today)" : ""}</p>
                <p className="cell-sub">{progressText(opened.plan.progress)}{opened.plan.updated_by?.name ? ` · last changed by ${opened.plan.updated_by.name}` : ""}</p>
              </div>
              <LoadedNote at={opened.at} busy={plan.loading} onRefresh={() => change(() => (void plan.reload(), true))} />
            </div>
            {clash ? (
              <Banner tone="warning" title="Someone else changed this plan" action={<Button size="sm" icon="refresh" onClick={() => void plan.reload()}>Load the latest</Button>}>
                Nothing was saved. Load the latest plan, then make your change again (your unsaved changes here are dropped).
              </Banner>
            ) : error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
            {note ? <Banner tone="success" action={<Button size="sm" variant="ghost" onClick={() => setNote(null)}>Close</Button>}>{note}</Banner> : null}
            {!opened.plan.can.edit ? <Banner tone="info">You can see this plan but not change it.</Banner> : null}
            {opened.plan.hidden_stops ? <p className="cell-sub">{opened.plan.hidden_stops} more stop{opened.plan.hidden_stops === 1 ? "" : "s"} in companies you do not manage stay on this plan, after these.</p> : null}

            {canEdit ? (
              <div className="vs-filters">
                <Field label="Load a beat" hint={dirty ? "Save or discard your changes first." : forDay.length ? `Beats for ${daysText(day ? [day] : [])} come first.` : "Its parties go after the stops already planned."}>
                  {(p) => (
                    <Select {...p} value="" disabled={dirty || !!busy || !live.length} onChange={(e) => void loadBeat(e.target.value)}>
                      <option value="">{routes.error ? "Could not load beats" : !routes.data ? "Loading…" : live.length ? "Choose a beat" : "No beats yet"}</option>
                      {forDay.length ? <optgroup label={`For ${daysText(day ? [day] : [])}`}>{forDay.map((r) => <option key={r.id} value={r.id}>{r.name} ({r.stops_count})</option>)}</optgroup> : null}
                      {others.length ? <optgroup label="Other beats">{others.map((r) => <option key={r.id} value={r.id}>{r.name} · {daysText(r.days)} ({r.stops_count})</option>)}</optgroup> : null}
                    </Select>
                  )}
                </Field>
              </div>
            ) : null}

            {stops.length ? (
              <OrderedStops label="Planned stops" editable={canEdit}
                items={stops.map((x) => ({
                  key: `${x.workspace_id}:${x.party_id}`, name: x.name,
                  sub: [s.sameOrg.length > 1 ? x.company : null, x.area].filter(Boolean).join(" · ") || undefined,
                  badge: x.status === "visited" ? <Badge tone="success">Visited</Badge> : x.status === "skipped" ? <Badge>Skipped</Badge> : x.locked ? <Badge>Has a visit</Badge> : null,
                  locked: x.locked ? "it has a visit" : null,
                }))}
                onMove={(i, d) => setStops((l) => moveItem(l, i, d))}
                onRemove={(i) => setStops((l) => l.filter((_, j) => j !== i))} />
            ) : (
              <p className="muted">No stops on this plan yet.{canEdit ? " Load a beat or add parties below." : ""}</p>
            )}

            {canEdit ? (
              <div className="vs-add">
                {s.sameOrg.length > 1 ? <Field label="Company">{(p) => <CompanySelect id={p.id} value={co} onChange={setCo} />}</Field> : null}
                <Field label="Add a party">{() => <PartyPicker key={`${co}:${stops.length}`} ws={co} value={adding} onChange={add} />}</Field>
              </div>
            ) : null}
            <Field label="Notes for the day">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} disabled={!canEdit} value={notes} onChange={(e) => setNotes(e.target.value)} />}</Field>
            {canEdit ? (
              <div className="toolbar">
                <span className="cell-sub">{dirty ? "Unsaved changes" : "No changes"}</span>
                <div className="filters">
                  <Button variant="ghost" disabled={!dirty || !!busy} onClick={() => opened && (setStops(planKeys(opened.plan)), setNotes(opened.plan.notes ?? ""))}>Discard changes</Button>
                  <Button variant="primary" busy={busy === "save"} disabled={!dirty || clash || !!busy} onClick={() => void save()}>Save plan</Button>
                </div>
              </div>
            ) : null}
          </>
        )}
    </div>
  );
}

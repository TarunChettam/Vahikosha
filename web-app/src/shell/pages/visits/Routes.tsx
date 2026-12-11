// Routes (beats): a named, ordered list of parties of one company, with the days it is usually
// run and the person it is given to. Changing one sends only what changed, with the version it
// was opened at. Archived beats are kept, never deleted. Parties the editor cannot see stay on
// the beat, after theirs.

import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Loading, PageHeader, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { SearchBox, useDebounced } from "../../../ui/list";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { PartyPicker } from "../money/Entries";
import type { PartyRef } from "../money/shared";
import { DAYS, daysText, isClash, moveItem, routeCreate, routeFormOf, routePatch, routeProblems, type RouteForm } from "./logic";
import { OrderedStops } from "./OrderedStops";
import { CompanySelect, LoadError, OfflineNote, PersonSelect } from "./shared";
import type { Day, Route, RouteList } from "./types";

export function Routes({ online, onOpen }: { online: boolean; onOpen: (id: string | null) => void }) {
  const s = useSession();
  const [archived, setArchived] = useState(false);
  const [day, setDay] = useState<Day | "">("");
  const [q, setQ] = useState("");
  const dq = useDebounced(q.trim(), 250);
  const qs = new URLSearchParams();
  if (archived) qs.set("archived", "1");
  if (day) qs.set("day", day);
  if (dq) qs.set("q", dq);
  const list = useLoad<RouteList>(s.ws(`/routes?${qs}`));
  const rows = list.data?.routes ?? [];
  const canCreate = !!list.data?.can_create;
  const many = s.sameOrg.length > 1;
  return (
    <div className="form">
      <div className="toolbar">
        <div className="filters">
          <SearchBox value={q} onChange={setQ} placeholder="Search beats" />
          <label className="sr-only" htmlFor="rt-day">Day</label>
          <Select id="rt-day" value={day} onChange={(e) => setDay(e.target.value as Day | "")}>
            <option value="">Any day</option>
            {DAYS.map((d) => <option key={d.id} value={d.id}>{d.long}</option>)}
          </Select>
          <label className="check"><input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> <span>Show archived</span></label>
        </div>
        {canCreate ? <Button variant="primary" icon="add" disabled={!online} onClick={() => onOpen(null)}>New beat</Button> : null}
      </div>
      {list.error && !list.data ? <LoadError what="beats" error={list.error} onRetry={() => void list.reload()} />
        : !list.data ? <Loading label="Loading beats" />
        : !rows.length ? (
          <EmptyState icon="route" title={dq || day ? "No beats match" : "No beats yet"}
            action={canCreate && !dq && !day ? <Button variant="primary" icon="add" disabled={!online} onClick={() => onOpen(null)}>New beat</Button> : undefined}>
            <p>{canCreate ? "A beat is the parties visited together, in order, usually on set days." : "Beats given to you appear here. Your Owner or Administrator makes them."}</p>
          </EmptyState>
        ) : (
          <>
            <div className="table-wrap sales-table">
              <table className="table table-compact">
                <thead><tr><th>Beat</th>{many ? <th>Company</th> : null}<th>Days</th><th>Person</th><th className="num">Parties</th><th>Changed</th></tr></thead>
                <tbody>
                  {rows.map((r) => (
                    <tr key={r.id}>
                      <td><button type="button" className="link-btn" onClick={() => onOpen(r.id)}>{r.name}</button> {r.archived ? <Badge>Archived</Badge> : null}</td>
                      {many ? <td>{r.company.name}</td> : null}
                      <td>{daysText(r.days)}</td>
                      <td>{r.assigned_to?.name ?? <span className="muted">Not given</span>}</td>
                      <td className="num">{r.stops_count}{r.hidden_stops ? <span className="cell-sub"> +{r.hidden_stops}</span> : null}</td>
                      <td className="cell-sub">{formatDateTime(r.updated_at)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <ul className="sales-cards">
              {rows.map((r) => (
                <li key={r.id}>
                  <button type="button" className="sales-card" onClick={() => onOpen(r.id)}>
                    <span className="sales-card-top"><span className="cell-main">{r.name}</span>{r.archived ? <Badge>Archived</Badge> : <span className="cell-sub">{r.stops_count} parties</span>}</span>
                    <span className="cell-sub">{[many ? r.company.name : null, daysText(r.days), r.assigned_to?.name].filter(Boolean).join(" · ")}</span>
                  </button>
                </li>
              ))}
            </ul>
            <p className="muted">{rows.length} beat{rows.length === 1 ? "" : "s"}</p>
          </>
        )}
    </div>
  );
}

const blank = (ws: string): RouteForm => ({ workspace_id: ws, name: "", days: [], assigned_to: "", notes: "", stops: [] });

export function RouteEditor({ id, online, onBack, onOpen }: { id: string | null; online: boolean; onBack: () => void; onOpen: (id: string) => void }) {
  const s = useSession();
  const r = useLoad<Route>(id ? s.ws(`/routes/${id}`) : null);
  // The route as it was opened (its version above all) and the form.
  const [opened, setOpened] = useState<Route | null>(null);
  const [f, setF] = useState<RouteForm>(() => blank(s.workspaceId));
  const [initial, setInitial] = useState<RouteForm>(() => blank(s.workspaceId));
  const [adding, setAdding] = useState<PartyRef | null>(null);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clash, setClash] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [archiving, setArchiving] = useState(false);
  useEffect(() => {
    if (!r.data) return;
    const form = routeFormOf(r.data);
    setOpened(r.data);
    setF(form);
    setInitial(form);
    setClash(false);
    setError(null);
  }, [r.data]);

  const isNew = !id;
  const editable = online && (isNew ? true : !!opened?.can.edit);
  const canAssign = isNew ? s.can("routes", "assign") : !!opened?.can.assign;
  const problems = routeProblems(f);
  const body = isNew ? routeCreate(f) : opened ? routePatch(initial, f, opened.version) : null;
  const dirty = isNew ? !!(f.name || f.stops.length || f.notes || f.days.length || f.assigned_to) : !!body;
  const set = <K extends keyof RouteForm>(k: K, v: RouteForm[K]) => setF((x) => ({ ...x, [k]: v }));

  const back = () => {
    if (dirty && !window.confirm("Leave without saving? Your changes to this beat will be lost.")) return;
    onBack();
  };

  async function save() {
    setTried(true);
    setSaved(null);
    if (Object.keys(problems).length || !body) return;
    setBusy("save");
    setError(null);
    try {
      const out = await bridge.api<Route>(isNew ? "POST" : "PATCH", isNew ? s.ws("/routes") : s.ws(`/routes/${id}`), body);
      if (isNew) return onOpen(out.id);
      r.setData(out);
      setSaved("Beat saved.");
    } catch (e) {
      const m = (e as Error).message;
      setError(m);
      if (isClash(m)) setClash(true);
    } finally {
      setBusy(null);
    }
  }
  async function archive() {
    if (!opened) return;
    setBusy("archive");
    try {
      r.setData(await bridge.api<Route>("POST", s.ws(`/routes/${opened.id}/archive`), { version: opened.version }));
      setArchiving(false);
    } catch (e) {
      const m = (e as Error).message;
      setError(m);
      if (isClash(m)) setClash(true);
      setArchiving(false);
    } finally {
      setBusy(null);
    }
  }

  if (id && r.error && !r.data) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onBack}>Routes (beats)</Button></div>
        <LoadError what="this beat" error={r.error} onRetry={() => void r.reload()} />
      </div>
    );
  }
  if (id && !opened) return <Loading label="Opening beat" />;

  const ws = f.workspace_id;
  const company = s.sameOrg.find((w) => w.id === ws)?.name ?? opened?.company.name ?? "";
  return (
    <div className="page">
      <div><Button icon="back" variant="ghost" onClick={back}>Routes (beats)</Button></div>
      <PageHeader title={isNew ? "New beat" : opened!.name}
        subtitle={isNew ? "The parties visited together, in order." : [s.sameOrg.length > 1 ? company : null, daysText(opened!.days), opened!.updated_by?.name ? `changed by ${opened!.updated_by.name} ${formatDateTime(opened!.updated_at)}` : null].filter(Boolean).join(" · ")}
        actions={!isNew && opened?.can.archive ? <Button variant="ghost" disabled={!online || dirty} title={dirty ? "Save or discard your changes first" : undefined} onClick={() => setArchiving(true)}>Archive</Button> : undefined} />
      {!online ? <OfflineNote /> : null}
      {opened?.archived ? <Banner tone="warning">This beat is archived. It stays for history and cannot be loaded into plans.</Banner> : null}
      {!isNew && opened && !opened.can.edit && !opened.archived ? <Banner tone="info">You can see this beat but not change it.</Banner> : null}
      {clash ? (
        <Banner tone="warning" title="Someone else changed this beat" action={<Button size="sm" icon="refresh" onClick={() => void r.reload()}>Load the latest</Button>}>
          Nothing was saved. Load the latest, then make your change again (your unsaved changes here are dropped).
        </Banner>
      ) : error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
      {saved ? <Banner tone="success" action={<Button size="sm" variant="ghost" onClick={() => setSaved(null)}>Close</Button>}>{saved}</Banner> : null}

      <div className="vs-route-grid">
        <Card title="Beat">
          <div className="form">
            <Field label="Name" required error={tried ? problems.name ?? null : null}>{(p) => <TextInput {...p} maxLength={120} autoFocus={isNew} disabled={!editable} value={f.name} onChange={(e) => set("name", e.target.value)} />}</Field>
            {isNew && s.sameOrg.length > 1 ? <Field label="Company" hint="A beat's parties are all of one company.">{(p) => <CompanySelect id={p.id} value={ws} onChange={(v) => setF((x) => ({ ...x, workspace_id: v, stops: [], assigned_to: "" }))} />}</Field> : null}
            <fieldset className="vs-days" disabled={!editable}>
              <legend className="field-label">Days</legend>
              {DAYS.map((d) => (
                <label key={d.id} className="check">
                  <input type="checkbox" checked={f.days.includes(d.id)} onChange={(e) => set("days", e.target.checked ? [...f.days, d.id] : f.days.filter((x) => x !== d.id))} />
                  <span title={d.long}>{d.short}</span>
                </label>
              ))}
            </fieldset>
            {canAssign ? (
              <Field label="Given to" hint="They see this beat and can load it into their day.">
                {(p) => <PersonSelect id={p.id} ws={ws} value={f.assigned_to} emptyLabel="Nobody yet" onChange={(v) => set("assigned_to", v)} />}
              </Field>
            ) : (
              <p className="cell-sub">Given to: {opened?.assigned_to?.name ?? "nobody yet"}</p>
            )}
            <Field label="Notes" error={tried ? problems.notes ?? null : null}>{(p) => <textarea {...p} className="input textarea" rows={3} maxLength={2000} disabled={!editable} value={f.notes} onChange={(e) => set("notes", e.target.value)} />}</Field>
          </div>
        </Card>
        <Card title={`Parties in order (${f.stops.length})`}>
          <div className="form">
            {opened?.hidden_stops ? <p className="cell-sub">{opened.hidden_stops} more part{opened.hidden_stops === 1 ? "y" : "ies"} you cannot see stay on this beat, after these.</p> : null}
            {tried && problems.stops ? <Banner tone="danger">{problems.stops}</Banner> : null}
            {f.stops.length ? (
              <OrderedStops label="Parties on this beat" editable={editable}
                items={f.stops.map((x) => ({ key: x.party_id, name: x.name, sub: x.area ?? undefined }))}
                onMove={(i, d) => set("stops", moveItem(f.stops, i, d))}
                onRemove={(i) => set("stops", f.stops.filter((_, j) => j !== i))} />
            ) : <p className="muted">No parties yet.</p>}
            {editable ? (
              <Field label="Add a party" hint={`Parties of ${company || "this company"}; each goes at the end.`}>
                {() => (
                  <PartyPicker key={`${ws}:${f.stops.length}`} ws={ws} value={adding}
                    onChange={(p) => {
                      setAdding(null);
                      if (p && !f.stops.some((x) => x.party_id === p.id)) set("stops", [...f.stops, { party_id: p.id, name: p.name }]);
                    }} />
                )}
              </Field>
            ) : null}
          </div>
        </Card>
      </div>
      {editable ? (
        <div className="toolbar">
          <span className="cell-sub">{dirty ? "Unsaved changes" : "No changes"}</span>
          <div className="filters">
            {!isNew ? <Button variant="ghost" disabled={!dirty || !!busy} onClick={() => setF(initial)}>Discard changes</Button> : null}
            <Button variant="primary" busy={busy === "save"} disabled={!dirty || clash || !!busy} onClick={() => void save()}>{isNew ? "Create beat" : "Save beat"}</Button>
          </div>
        </div>
      ) : null}
      {archiving && opened ? (
        <Dialog open size="sm" title={`Archive ${opened.name}`} onClose={() => setArchiving(false)}
          footer={<><Button variant="ghost" onClick={() => setArchiving(false)}>Back</Button><Button variant="danger" busy={busy === "archive"} onClick={() => void archive()}>Archive</Button></>}>
          <p>It stays for history and on plans already made, but cannot be loaded into new plans.</p>
        </Dialog>
      ) : null}
    </div>
  );
}

// Transporters of one company: name, phone, GSTIN and a note of their vehicles. Archived ones
// stay on old dispatches and can be shown; they are never deleted.

import { useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Dialog, EmptyState, Field, Loading, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { LoadError } from "./shared";
import type { Transporter, TransporterList } from "./types";

export function Transporters({ online }: { online: boolean }) {
  const s = useSession();
  const [ws, setWs] = useState(s.workspaceId);
  const [archived, setArchived] = useState(false);
  const list = useLoad<TransporterList>(s.ws(`/dispatch/transporters?workspace_id=${encodeURIComponent(ws)}${archived ? "&archived=1" : ""}`));
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [archiving, setArchiving] = useState<Transporter | null>(null);
  const rows = list.data?.transporters ?? [];
  const canEdit = !!list.data?.can_edit;

  async function archive(t: Transporter) {
    setBusy(t.id);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/dispatch/transporters/${t.id}/archive`));
      setArchiving(null);
      await list.reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="form">
      <div className="toolbar">
        <div className="filters">
          {s.sameOrg.length > 1 ? (
            <>
              <label className="sr-only" htmlFor="tr-co">Company</label>
              <Select id="tr-co" value={ws} onChange={(e) => setWs(e.target.value)}>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
          <label className="check"><input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> <span>Show archived</span></label>
        </div>
        {canEdit ? <Button variant="primary" icon="add" disabled={!online} onClick={() => setAdding(true)}>Add transporter</Button> : null}
      </div>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {list.error && !list.data ? <LoadError what="transporters" error={list.error} onRetry={() => void list.reload()} />
        : !list.data ? <Loading label="Loading transporters" />
        : !rows.length ? (
          <EmptyState icon="dispatch" title="No transporters yet"
            action={canEdit ? <Button variant="primary" icon="add" disabled={!online} onClick={() => setAdding(true)}>Add transporter</Button> : undefined}>
            <p>{canEdit ? "Add the lorry services you use. A dispatch can also go by your own vehicle." : "Your role can see transporters but not add them."}</p>
          </EmptyState>
        ) : (
          <>
            <div className="table-wrap sales-table">
              <table className="table table-compact">
                <thead><tr><th>Name</th><th>Phone</th><th>GSTIN</th><th>Vehicles</th><th>Added</th>{canEdit ? <th className="actions"><span className="sr-only">Actions</span></th> : null}</tr></thead>
                <tbody>
                  {rows.map((t) => (
                    <tr key={t.id}>
                      <td><span className="cell-main">{t.name}</span> {t.archived ? <Badge>Archived</Badge> : null}</td>
                      <td>{t.phone ? <a href={`tel:${t.phone}`}>{t.phone}</a> : "—"}</td>
                      <td className="mono">{t.gstin ?? "—"}</td>
                      <td className="pre-wrap">{t.vehicles_note ?? "—"}</td>
                      <td className="cell-sub">{formatDateTime(t.created_at)}</td>
                      {canEdit ? <td className="actions">{!t.archived ? <Button size="sm" variant="ghost" disabled={!online} onClick={() => setArchiving(t)}>Archive</Button> : null}</td> : null}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <ul className="sales-cards">
              {rows.map((t) => (
                <li key={t.id} className="tr-card">
                  <div className="sales-card-top"><span className="cell-main">{t.name}</span>{t.archived ? <Badge>Archived</Badge> : null}</div>
                  {t.phone ? <a className="link-btn" href={`tel:${t.phone}`}>{t.phone}</a> : null}
                  {t.gstin ? <span className="cell-sub mono">GSTIN {t.gstin}</span> : null}
                  {t.vehicles_note ? <span className="cell-sub pre-wrap">{t.vehicles_note}</span> : null}
                  {canEdit && !t.archived ? <div><Button size="sm" variant="ghost" disabled={!online} onClick={() => setArchiving(t)}>Archive</Button></div> : null}
                </li>
              ))}
            </ul>
            <p className="muted">{rows.length} transporter{rows.length === 1 ? "" : "s"}</p>
          </>
        )}
      {adding ? <AddDialog ws={ws} onClose={() => setAdding(false)} onDone={() => (setAdding(false), void list.reload())} /> : null}
      {archiving ? (
        <Dialog open title={`Archive ${archiving.name}`} size="sm" onClose={() => setArchiving(null)}
          footer={<><Button variant="ghost" onClick={() => setArchiving(null)}>Back</Button><Button variant="danger" busy={busy === archiving.id} onClick={() => void archive(archiving)}>Archive</Button></>}>
          <p>It stays on dispatches already made but cannot be chosen for new ones.</p>
        </Dialog>
      ) : null}
    </div>
  );
}

function AddDialog({ ws, onClose, onDone }: { ws: string; onClose: () => void; onDone: () => void }) {
  const s = useSession();
  const [name, setName] = useState("");
  const [phone, setPhone] = useState("");
  const [gstin, setGstin] = useState("");
  const [vehicles, setVehicles] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tried, setTried] = useState(false);
  const g = gstin.trim();
  const gstinErr = g && !/^[0-9A-Za-z]{15}$/.test(g) ? "A GSTIN has 15 letters and digits." : null;
  const nameErr = name.trim() ? null : "Give the transporter's name.";
  async function save() {
    setTried(true);
    if (nameErr || gstinErr) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws("/dispatch/transporters"), { workspace_id: ws, name: name.trim(), phone: phone.trim() || null, gstin: g || null, vehicles_note: vehicles.trim() || null });
      onDone();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open title="Add transporter" onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" busy={busy} onClick={() => void save()}>Add</Button></>}>
      <div className="form">
        {error ? <Banner tone="danger" title="Not added">{error}</Banner> : null}
        <Field label="Name" required error={tried ? nameErr : null}>{(p) => <TextInput {...p} maxLength={120} autoFocus value={name} onChange={(e) => setName(e.target.value)} />}</Field>
        <Field label="Phone">{(p) => <TextInput {...p} type="tel" maxLength={30} value={phone} onChange={(e) => setPhone(e.target.value)} />}</Field>
        <Field label="GSTIN" error={tried ? gstinErr : null}>{(p) => <TextInput {...p} maxLength={15} value={gstin} onChange={(e) => setGstin(e.target.value.toUpperCase())} />}</Field>
        <Field label="Vehicles" hint="Lorry numbers or sizes they usually send.">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={500} value={vehicles} onChange={(e) => setVehicles(e.target.value)} />}</Field>
      </div>
    </Dialog>
  );
}

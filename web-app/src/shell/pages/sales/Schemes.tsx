// Schemes for one party (or its party group): a slab rate, a discount, or free quantity. Never
// company-wide. The best scheme for a line is applied by the server when the order is priced.

import { useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Dialog, EmptyState, Field, Loading, Select, TextInput } from "../../../ui/kit";
import { Segmented } from "../../../ui/list";
import { dmy, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { toPaise } from "../money/shared";
import type { GstMode } from "../products/prices";
import { CompanyProductPicker, type ProductHit } from "./shared";
import { parsePercent, parseQty } from "./logic";
import type { Scheme, SchemeKind } from "./types";

export function PartySchemes({ partyId, partyName, group }: { partyId: string; partyName: string; group: { id: string; name: string } | null }) {
  const s = useSession();
  const [archived, setArchived] = useState(false);
  const list = useLoad<{ schemes: Scheme[]; can_edit: boolean }>(s.ws(`/sales/schemes?party_id=${encodeURIComponent(partyId)}${archived ? "&include_archived=true" : ""}`));
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  async function archive(id: string) {
    setBusy(id);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/sales/schemes/${id}/archive`), {});
      await list.reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }
  const canEdit = !!list.data?.can_edit;
  return (
    <div className="form">
      <div className="toolbar">
        <p className="muted">Schemes apply to this party{group ? ` and its group (${group.name})` : ""} only. On each line the one that gives the lowest price is used.</p>
        <div className="filters">
          <label className="check"><input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> <span>Show archived</span></label>
          {canEdit ? <Button variant="primary" icon="add" onClick={() => setAdding(true)}>Add scheme</Button> : null}
        </div>
      </div>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {list.error ? (
        <Banner tone="danger" title="Could not load schemes" action={<Button size="sm" icon="refresh" onClick={() => void list.reload()}>Try again</Button>}>{list.error}</Banner>
      ) : !list.data ? <Loading label="Loading schemes" /> : !list.data.schemes.length ? (
        <EmptyState icon="price-list" title="No scheme for this party">
          {canEdit ? <p>Add a slab rate, a discount or free quantity for {partyName}.</p> : <p>Schemes are set by people who can edit prices.</p>}
        </EmptyState>
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead><tr><th>Scheme</th><th>For</th><th>Product</th><th className="hide-sm">Valid</th>{canEdit ? <th className="actions"><span className="sr-only">Actions</span></th> : null}</tr></thead>
            <tbody>
              {list.data.schemes.map((sc) => (
                <tr key={sc.id}>
                  <td>
                    <div className="cell-main">{sc.text.replace(/^Scheme: /, "")}</div>
                    {sc.note ? <div className="cell-sub">{sc.note}</div> : null}
                    {sc.archived ? <Badge>Archived</Badge> : null}
                  </td>
                  <td>{sc.group ? <>Group: {sc.group.name}</> : sc.party?.name ?? partyName}</td>
                  <td>{sc.product?.name ?? <span className="muted">All products</span>}</td>
                  <td className="hide-sm num">{sc.valid_from || sc.valid_to ? `${sc.valid_from ? dmy(sc.valid_from) : "Any time"} to ${sc.valid_to ? dmy(sc.valid_to) : "no end"}` : "Always"}</td>
                  {canEdit ? <td className="actions">{!sc.archived ? <Button size="sm" variant="ghost" busy={busy === sc.id} onClick={() => void archive(sc.id)}>Archive</Button> : null}</td> : null}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {adding ? <SchemeDialog partyId={partyId} partyName={partyName} group={group} onClose={() => setAdding(false)} onSaved={() => (setAdding(false), void list.reload())} /> : null}
    </div>
  );
}

function SchemeDialog({ partyId, partyName, group, onClose, onSaved }: { partyId: string; partyName: string; group: { id: string; name: string } | null; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const [kind, setKind] = useState<SchemeKind>("discount");
  const [forGroup, setForGroup] = useState(false);
  const [product, setProduct] = useState<ProductHit | null>(null);
  const [f, setF] = useState({ min: "", rate: "", mode: "before" as GstMode, disc: "", buy: "", free: "", from: "", to: "", note: "" });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const set = (k: keyof typeof f, v: string) => setF((x) => ({ ...x, [k]: v }));
  async function save() {
    setError(null);
    const min = f.min.trim() ? parseQty(f.min) : 0;
    if (min == null) return setError("The minimum quantity is not valid.");
    const body: Record<string, unknown> = {
      kind, min_qty: min, product_id: product?.id ?? null, valid_from: f.from || null, valid_to: f.to || null, note: f.note.trim() || null,
      ...(forGroup && group ? { group_id: group.id } : { party_id: partyId }),
    };
    if (kind === "slab") {
      const r = toPaise(f.rate);
      if (r == null) return setError("Enter the scheme rate in rupees.");
      Object.assign(body, { rate_paise: r, gst_mode: f.mode });
    } else if (kind === "discount") {
      const d = parsePercent(f.disc);
      if (d == null) return setError("Enter a discount from 0.01% to 100%.");
      body.discount_bp = d;
    } else {
      const b = parseQty(f.buy);
      const fr = parseQty(f.free);
      if (b == null || fr == null) return setError("Enter how many to buy and how many come free.");
      Object.assign(body, { buy_qty: b, free_qty: fr });
    }
    if (f.from && f.to && f.to < f.from) return setError("The scheme ends before it starts.");
    setBusy(true);
    try {
      await bridge.api("POST", s.ws("/sales/schemes"), body);
      onSaved();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open title={`Add a scheme for ${forGroup && group ? group.name : partyName}`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} onClick={() => void save()}>Add scheme</Button></>}>
      <div className="form" onKeyDown={(e) => (e.ctrlKey || e.metaKey) && e.key === "Enter" && void save()}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Segmented label="Kind of scheme" value={kind} onChange={setKind} options={[{ id: "discount", label: "Discount" }, { id: "slab", label: "Slab rate" }, { id: "free", label: "Free quantity" }]} />
        {group ? (
          <Field label="Applies to">
            {(p) => (
              <Select {...p} value={forGroup ? "group" : "party"} onChange={(e) => setForGroup(e.target.value === "group")}>
                <option value="party">{partyName} only</option>
                <option value="group">Every party in {group.name}</option>
              </Select>
            )}
          </Field>
        ) : null}
        <Field label="Product" hint="Leave empty for every product.">
          {() => product ? (
            <div className="picked"><span className="cell-main">{product.name}</span><Button size="sm" variant="ghost" onClick={() => setProduct(null)}>Change</Button></div>
          ) : <CompanyProductPicker ws={s.workspaceId} onPick={setProduct} />}
        </Field>
        {kind === "slab" ? (
          <div className="form-row">
            <Field label="Rate (₹)" required>{(p) => <TextInput {...p} inputMode="decimal" value={f.rate} onChange={(e) => set("rate", e.target.value)} />}</Field>
            <Field label="Rate is">
              {(p) => <Select {...p} value={f.mode} onChange={(e) => set("mode", e.target.value)}><option value="before">Before GST</option><option value="with">With GST</option></Select>}
            </Field>
          </div>
        ) : kind === "discount" ? (
          <Field label="Discount (%)" required>{(p) => <TextInput {...p} inputMode="decimal" value={f.disc} onChange={(e) => set("disc", e.target.value)} />}</Field>
        ) : (
          <div className="form-row">
            <Field label="For every (quantity bought)" required>{(p) => <TextInput {...p} inputMode="decimal" value={f.buy} onChange={(e) => set("buy", e.target.value)} />}</Field>
            <Field label="Free quantity" required>{(p) => <TextInput {...p} inputMode="decimal" value={f.free} onChange={(e) => set("free", e.target.value)} />}</Field>
          </div>
        )}
        <Field label="From quantity" hint={kind === "free" ? "Optional. The scheme starts at this quantity." : "Optional. For example 50 for a rate from 50 units."}>
          {(p) => <TextInput {...p} inputMode="decimal" value={f.min} onChange={(e) => set("min", e.target.value)} />}
        </Field>
        <div className="form-row">
          <Field label="Valid from">{(p) => <TextInput {...p} type="date" value={f.from} onChange={(e) => set("from", e.target.value)} />}</Field>
          <Field label="Valid to">{(p) => <TextInput {...p} type="date" value={f.to} onChange={(e) => set("to", e.target.value)} />}</Field>
        </div>
        <Field label="Note">{(p) => <TextInput {...p} value={f.note} maxLength={300} onChange={(e) => set("note", e.target.value)} />}</Field>
        {kind === "free" && f.buy && f.free && parseQty(f.buy) && parseQty(f.free) ? <p className="cell-sub">{qty(parseQty(f.free)!)} free on every {qty(parseQty(f.buy)!)}.</p> : null}
      </div>
    </Dialog>
  );
}

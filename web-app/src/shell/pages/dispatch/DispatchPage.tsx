// One dispatch: its status, shipping details, lines, history and the buttons the server says
// this person may press (the `can` flags). Packing is optional: a planned dispatch may go out
// directly. Delivery is a date, an optional received-by name and a note; no signature and no
// location. Phase 5d: files (a signed delivery copy, damage photos) are kept on the dispatch in
// Vahikosha, apart from the delivery itself. Nothing here writes to Tally.

import { useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Card, Dialog, Field, Icon, Loading, PageHeader, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { dmy, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { inr, toPaise, todayIso } from "../money/shared";
import { qtyText } from "../sales/logic";
import { FreeStock } from "../sales/shared";
import {
  deliveryDateProblem, dsHistoryText, isClash, editInput, editLineProblems, editProblems, editedLines, freightText, shipInput, shipProblems,
  type EditForm, type Selection, type ShipForm,
} from "./logic";
import { DsStatusBadge, LoadError, OfflineNote, TallyInvoiceChip, TransporterSelect } from "./shared";
import type { Dispatch } from "./types";
import { Attachments, FilesBadge } from "../attachments/Attachments";

type Ask = "dispatch" | "deliver" | "return" | "cancel" | "edit";

export function DispatchPage({ id, onBack, onPrint, online }: { id: string; onBack: () => void; onPrint: (id: string) => void; online: boolean }) {
  const s = useSession();
  const ds = useLoad<Dispatch>(s.ws(`/dispatch/${id}`));
  const [asking, setAsking] = useState<Ask | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState(0);
  /** After a clash: fetch the latest, then open the same dialog again with it. */
  const reopen = () => {
    const a = asking;
    setAsking(null);
    void ds.reload().then(() => (setAsking(a), setOpened((n) => n + 1)));
  };

  if (ds.error && !ds.data) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onBack}>Dispatch</Button></div>
        <LoadError what="this dispatch" error={ds.error === "not found" ? "This dispatch does not exist or your role cannot see it." : ds.error} onRetry={() => void ds.reload()} />
      </div>
    );
  }
  if (!ds.data) return <Loading label="Opening dispatch" />;
  const d = ds.data;
  const c = d.can;

  /** Send an action; on a version clash show the latest. Returns whether it worked. */
  async function send(path: string, body: Record<string, unknown>, method: "POST" | "PATCH" = "POST"): Promise<string | null> {
    setBusy(path);
    setError(null);
    try {
      ds.setData(await bridge.api<Dispatch>(method, s.ws(`/dispatch/${d.id}${path}`), body));
      setAsking(null);
      return null;
    } catch (e) {
      const m = (e as Error).message;
      if (/changed this dispatch/i.test(m)) void ds.reload();
      return m;
    } finally {
      setBusy(null);
    }
  }

  const openOrder = () => s.go("sales", `doc:${d.order.id}`);
  const transport = d.transporter?.name ?? (d.vehicle_no ? "Own vehicle" : null);
  return (
    <div className="page">
      <div><Button icon="back" variant="ghost" onClick={onBack}>Dispatch</Button></div>
      <PageHeader
        title={`Dispatch ${d.label}`}
        subtitle={[d.party.name, d.company.name, `Order ${d.order.label}`].filter(Boolean).join(" · ")}
        actions={
          <>
            {d.status === "planned" || d.status === "packed" ? <Button icon="print" onClick={() => onPrint(d.id)}>Pick list</Button> : <Button icon="print" variant="ghost" onClick={() => window.print()}>Print</Button>}
            {c.edit ? <Button icon="edit" disabled={!online} onClick={() => setAsking("edit")}>Edit</Button> : null}
            {c.cancel ? <Button variant="ghost" disabled={!online} onClick={() => setAsking("cancel")}>Cancel dispatch</Button> : null}
            {c.return ? <Button disabled={!online} onClick={() => setAsking("return")}>Returned undelivered</Button> : null}
            {c.pack ? <Button icon="inventory" busy={busy === "/pack"} disabled={!online} onClick={() => void send("/pack", { version: d.version }).then((m) => m && setError(m))}>Mark packed</Button> : null}
            {c.dispatch ? <Button variant="primary" icon="dispatch" disabled={!online} onClick={() => setAsking("dispatch")}>Dispatched</Button> : null}
            {c.deliver ? <Button variant="primary" icon="approve" disabled={!online} onClick={() => setAsking("deliver")}>Delivered</Button> : null}
          </>
        }
      />
      <div className="badge-stack">
        <DsStatusBadge status={d.status} />
        <TallyInvoiceChip made={d.tally_invoice.made} numbers={d.tally_invoice.numbers} />
        {d.order.status === "cancelled" ? <span className="cell-sub">Order cancelled</span> : null}
        <FilesBadge count={d.attachments_count} />
      </div>
      {!online ? <OfflineNote /> : null}
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {ds.error ? <Banner tone="warning" title="Could not refresh">{ds.error}</Banner> : null}
      {d.order.status === "cancelled" && (d.status === "planned" || d.status === "packed") ? (
        <Banner tone="warning">The order was cancelled. Cancel this dispatch; it cannot be sent.</Banner>
      ) : null}
      {d.cancel_reason ? (
        <Banner tone="info" title={d.status === "returned_undelivered" ? "Returned undelivered" : "Cancelled"}>
          {d.cancel_reason}{d.cancelled_by?.name ? ` · ${d.cancelled_by.name}, ${formatDateTime(d.cancelled_at)}` : ""}. The quantity is free to dispatch again.
        </Banner>
      ) : null}
      {d.status === "delivered" ? (
        <Banner tone="success" title={`Delivered on ${dmy(d.delivered_on)}`}>
          {d.received_by ? `Received by ${d.received_by}.` : "Received-by name not given."}{d.delivery_note ? ` ${d.delivery_note}` : ""}
        </Banner>
      ) : null}

      <div className="ds-grid">
        <Card title="Shipping">
          <dl className="kv">
            <dt>Planned for</dt><dd className="num">{dmy(d.planned_date)}</dd>
            <dt>Dispatched</dt><dd className="num">{d.dispatch_date ? dmy(d.dispatch_date) : "Not yet"}</dd>
            <dt>Transport</dt><dd>{transport ?? "—"}{d.vehicle_no ? <div className="cell-sub">Vehicle {d.vehicle_no}</div> : null}</dd>
            <dt>LR</dt><dd>{d.lr_no ? <>{d.lr_no}{d.lr_date ? <span className="cell-sub"> · {dmy(d.lr_date)}</span> : null}</> : "—"}</dd>
            <dt>Freight</dt><dd>{d.freight_paise != null ? <span className="num">{inr(d.freight_paise)}</span> : "—"}{d.freight_paid_by ? <span className="cell-sub"> · paid by {d.freight_paid_by === "us" ? "us" : "the party"}</span> : null}</dd>
            <dt>Packages</dt><dd>{d.packages ?? "—"}{d.weight_note ? <span className="cell-sub"> · {d.weight_note}</span> : null}</dd>
          </dl>
        </Card>
        <Card title="Order and party">
          <dl className="kv">
            <dt>Order</dt>
            <dd>{s.can("sales") ? <button type="button" className="link-btn mono" onClick={openOrder}>{d.order.label}</button> : <span className="mono">{d.order.label}</span>}{d.order.doc_date ? <span className="cell-sub"> · {dmy(d.order.doc_date)}</span> : null}</dd>
            <dt>Party</dt><dd>{d.party.name}</dd>
            {d.company.name ? <><dt>Company</dt><dd>{d.company.name}</dd></> : null}
            {d.salesperson?.name ? <><dt>Salesperson</dt><dd>{d.salesperson.name}</dd></> : null}
            <dt>Ship to</dt><dd className="pre-wrap">{d.ship_to ?? "—"}</dd>
            <dt>Tally invoice</dt><dd>{d.tally_invoice.made ? d.tally_invoice.numbers.join(", ") || "Made" : "Not made yet"}</dd>
          </dl>
        </Card>
      </div>

      <Card title="Lines">
        <div className="table-wrap doc-lines">
          <table className="table table-compact">
            <thead>
              <tr><th>Product</th><th className="num-col">Ordered</th><th className="num-col">On other dispatches</th><th className="num-col">This dispatch</th><th className="col-stock">Free stock</th></tr>
            </thead>
            <tbody>
              {d.lines.length === 0 ? <tr><td colSpan={5} className="muted">No lines.</td></tr> : d.lines.map((l) => (
                <tr key={l.sales_line_id}>
                  <td className="line-cell-product"><div className="cell-main">{l.product.name}</div>{l.product.tally_item && l.product.tally_item !== l.product.name ? <div className="cell-sub">Tally: {l.product.tally_item}</div> : null}</td>
                  <td className="num num-col" data-label="Ordered"><span className="qty-free">{qty(l.qty, l.unit)}{l.free_qty ? <span className="cell-sub"> +{qty(l.free_qty)} free</span> : null}</span></td>
                  <td className="num num-col" data-label="On other dispatches">{l.elsewhere_qty ? qty(l.elsewhere_qty) : "—"}</td>
                  <td className="num num-col cell-main" data-label="This dispatch">{qty(l.this_qty, l.unit)}</td>
                  <td className="col-stock" data-label="Free stock"><FreeStock f={l.free_stock} unit={l.unit} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Card>

      {d.notes ? <Card title="Notes"><p className="pre-wrap">{d.notes}</p></Card> : null}

      {d.attachments_count !== null ? (
        <Attachments frame="card" kind="dispatch" targetId={d.id} ws={d.company.id}
          emptyText="No files yet. Add a photo of the signed delivery copy or LR, or of any damage."
          onCount={(n) => { if (n !== (d.attachments_count ?? 0)) void ds.reload(); }} />
      ) : null}

      <Card title="History">
        {d.history.length ? (
          <ol className="timeline">
            {d.history.map((h, i) => (
              <li key={i}>
                <span className="timeline-icon"><Icon name="history" size={16} /></span>
                <div>
                  <div className="cell-main">{dsHistoryText(h.action, h.detail)}</div>
                  <div className="cell-sub">{h.by ?? "Vahikosha"} · {formatDateTime(h.at)}</div>
                </div>
              </li>
            ))}
          </ol>
        ) : <p className="muted">No history yet.</p>}
      </Card>

      {asking === "dispatch" ? <ShipDialog key={opened} d={d} onReopen={reopen} busy={busy === "/dispatch"} onClose={() => setAsking(null)} onSend={(b) => send("/dispatch", b)} /> : null}
      {asking === "deliver" ? <DeliverDialog key={opened} d={d} onReopen={reopen} busy={busy === "/deliver"} onClose={() => setAsking(null)} onSend={(b) => send("/deliver", b)} /> : null}
      {asking === "cancel" || asking === "return" ? (
        <ReasonDialog key={opened} kind={asking} d={d} onReopen={reopen} busy={busy === `/${asking}`} onClose={() => setAsking(null)} onSend={(b) => send(`/${asking}`, b)} />
      ) : null}
      {asking === "edit" ? <EditDialog key={opened} d={d} onReopen={reopen} busy={busy === ""} onClose={() => setAsking(null)} onSend={(b) => send("", b, "PATCH")} /> : null}
    </div>
  );
}

type Send = (body: Record<string, unknown>) => Promise<string | null>;
type DialogProps = { d: Dispatch; busy: boolean; onClose: () => void; onSend: Send; onReopen: () => void };

/** The last error of a dialog, and whether it was a clash with someone else's change. After a
 *  clash the dialog refuses to save again until it is reopened with the latest values. */
function useGuard() {
  const [error, setError] = useState<string | null>(null);
  const [clash, setClash] = useState(false);
  const run = async (p: Promise<string | null>) => {
    const m = await p;
    setError(m);
    if (isClash(m)) setClash(true);
  };
  return { error, clash, run };
}

function GuardBanner({ g, onReopen }: { g: ReturnType<typeof useGuard>; onReopen: () => void }) {
  if (g.clash) {
    return (
      <Banner tone="warning" title="Someone else changed this dispatch" action={<Button size="sm" icon="refresh" onClick={onReopen}>Reopen to see the latest</Button>}>
        Nothing was saved. Reopen the dialog to see their change, then make yours again.
      </Banner>
    );
  }
  return g.error ? <Banner tone="danger" title="Not saved">{g.error}</Banner> : null;
}

function ShipDialog({ d: live, busy, onClose, onSend, onReopen }: DialogProps) {
  // Everything as it was when the dialog opened, the version above all: a save never goes out
  // with a newer version than the values the person saw.
  const [d] = useState(live);
  const guard = useGuard();
  const today = todayIso();
  const [f, setF] = useState<ShipForm>({
    dispatch_date: today, transporter_id: d.transporter?.id ?? "", vehicle_no: d.vehicle_no ?? "", lr_no: d.lr_no ?? "", lr_date: d.lr_date ?? "",
    freight: freightText(d.freight_paise), freight_paid_by: d.freight_paid_by ?? "", packages: d.packages ? String(d.packages) : "", weight_note: d.weight_note ?? "", note: "",
  });
  const [tried, setTried] = useState(false);
  const problems = shipProblems(f, today, toPaise);
  const set = (k: keyof ShipForm) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));
  async function go() {
    setTried(true);
    if (Object.keys(problems).length) return;
    await guard.run(onSend(shipInput(f, d.version, toPaise)));
  }
  const err = (k: string) => (tried ? problems[k] ?? null : null);
  return (
    <Dialog open title={`Dispatched · ${d.label}`} onClose={onClose} size="lg"
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" icon="dispatch" busy={busy} disabled={guard.clash} onClick={() => void go()}>Mark dispatched</Button></>}>
      <div className="form">
        <GuardBanner g={guard} onReopen={onReopen} />
        <p>The goods have left. {d.status === "planned" ? "Packing is optional; this marks it dispatched straight away." : ""}</p>
        <div className="form-row">
          <Field label="Dispatch date" required error={err("dispatch_date")}>{(p) => <TextInput {...p} type="date" max={today} value={f.dispatch_date} onChange={set("dispatch_date")} />}</Field>
          <Field label="Transporter">{(p) => <TransporterSelect id={p.id} ws={d.company.id} value={f.transporter_id} onChange={(v) => setF((x) => ({ ...x, transporter_id: v }))} />}</Field>
          <Field label="Vehicle number">{(p) => <TextInput {...p} maxLength={30} value={f.vehicle_no} onChange={set("vehicle_no")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="LR number">{(p) => <TextInput {...p} maxLength={50} value={f.lr_no} onChange={set("lr_no")} />}</Field>
          <Field label="LR date" error={err("lr_date")}>{(p) => <TextInput {...p} type="date" value={f.lr_date} onChange={set("lr_date")} />}</Field>
          <Field label="Packages" error={err("packages")}>{(p) => <TextInput {...p} inputMode="numeric" value={f.packages} onChange={set("packages")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="Freight (₹)" error={err("freight")}>{(p) => <TextInput {...p} inputMode="decimal" value={f.freight} onChange={set("freight")} />}</Field>
          <Field label="Freight paid by">
            {(p) => (
              <Select {...p} value={f.freight_paid_by} onChange={(e) => setF((x) => ({ ...x, freight_paid_by: e.target.value as ShipForm["freight_paid_by"] }))}>
                <option value="">Not set</option><option value="us">Us</option><option value="party">The party</option>
              </Select>
            )}
          </Field>
          <Field label="Weight">{(p) => <TextInput {...p} maxLength={100} value={f.weight_note} onChange={set("weight_note")} placeholder="e.g. 240 kg" />}</Field>
        </div>
        <Field label="Note" hint="For example “own vehicle” or the driver's name. Added to the dispatch's notes.">
          {(p) => <TextInput {...p} maxLength={500} value={f.note} onChange={set("note")} />}
        </Field>
      </div>
    </Dialog>
  );
}

function DeliverDialog({ d: live, busy, onClose, onSend, onReopen }: DialogProps) {
  // Everything as it was when the dialog opened, the version above all: a save never goes out
  // with a newer version than the values the person saw.
  const [d] = useState(live);
  const guard = useGuard();
  const today = todayIso();
  const [on, setOn] = useState(today);
  const [by, setBy] = useState("");
  const [note, setNote] = useState("");
  const [tried, setTried] = useState(false);
  const problem = deliveryDateProblem(on, d.dispatch_date, today);
  async function go() {
    setTried(true);
    if (problem) return;
    await guard.run(onSend({ version: d.version, delivered_on: on, received_by: by.trim() || null, note: note.trim() || null }));
  }
  return (
    <Dialog open title={`Delivered · ${d.label}`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" icon="approve" busy={busy} disabled={guard.clash} onClick={() => void go()}>Mark delivered</Button></>}>
      <div className="form">
        <GuardBanner g={guard} onReopen={onReopen} />
        <p>Record that the party received the goods. Delivered is final.</p>
        <Field label="Delivered on" required error={tried ? problem : null}>{(p) => <TextInput {...p} type="date" min={d.dispatch_date ?? undefined} max={today} value={on} onChange={(e) => setOn(e.target.value)} />}</Field>
        <Field label="Received by (optional)">{(p) => <TextInput {...p} maxLength={120} value={by} onChange={(e) => setBy(e.target.value)} />}</Field>
        <Field label="Note (optional)">{(p) => <TextInput {...p} maxLength={500} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
      </div>
    </Dialog>
  );
}

function ReasonDialog({ kind, d: live, busy, onClose, onSend, onReopen }: DialogProps & { kind: "cancel" | "return" }) {
  const [d] = useState(live);
  const guard = useGuard();
  const [reason, setReason] = useState("");
  const cancel = kind === "cancel";
  return (
    <Dialog open title={cancel ? `Cancel ${d.label}` : `Returned undelivered · ${d.label}`} onClose={onClose} size="sm"
      footer={<>
        <Button variant="ghost" onClick={onClose}>Back</Button>
        <Button variant="danger" busy={busy} disabled={!reason.trim() || guard.clash} onClick={() => void guard.run(onSend({ version: d.version, reason: reason.trim() }))}>{cancel ? "Cancel dispatch" : "Mark returned"}</Button>
      </>}>
      <div className="form">
        <GuardBanner g={guard} onReopen={onReopen} />
        <p>{cancel ? "The dispatch stays in the list as cancelled, with your reason. Its quantity is free to dispatch again." : "The goods came back without being delivered. The quantity is free to dispatch again. This is final."}</p>
        <Field label="Why" required>{(p) => <TextInput {...p} maxLength={300} autoFocus value={reason} onChange={(e) => setReason(e.target.value)} />}</Field>
      </div>
    </Dialog>
  );
}

function EditDialog({ d: live, busy, onClose, onSend, onReopen }: DialogProps) {
  // Everything as it was when the dialog opened, the version above all: a save never goes out
  // with a newer version than the values the person saw.
  const [d] = useState(live);
  const guard = useGuard();
  const today = todayIso();
  const [initial] = useState<EditForm>(() => ({
    planned_date: d.planned_date ?? "", transporter_id: d.transporter?.id ?? "", vehicle_no: d.vehicle_no ?? "", lr_no: d.lr_no ?? "", lr_date: d.lr_date ?? "",
    freight: freightText(d.freight_paise), freight_paid_by: d.freight_paid_by ?? "", packages: d.packages ? String(d.packages) : "",
    weight_note: d.weight_note ?? "", ship_to: d.ship_to ?? "", notes: d.notes ?? "",
  }));
  const [f, setF] = useState<EditForm>(initial);
  const [sel, setSel] = useState<Selection>(() => Object.fromEntries(d.part_lines.map((l) => [l.sales_line_id, l.this_qty ? qtyText(l.this_qty) : ""])));
  const [tried, setTried] = useState(false);
  const problems = editProblems(f, d.planned_date, today, toPaise);
  const lineProblems = d.can.edit_lines ? editLineProblems(d.part_lines, sel) : {};
  const set = (k: keyof EditForm) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));
  async function go() {
    setTried(true);
    if (Object.keys(problems).length || Object.keys(lineProblems).length) return;
    const ed = d.can.edit_lines ? editedLines(sel, d.part_lines) : null;
    const body = editInput(initial, f, d.version, toPaise, ed?.changed ? ed.lines : undefined);
    // Nothing changed: nothing to send (and no empty "Changed" in the history).
    if (Object.keys(body).length === 1) return onClose();
    await guard.run(onSend(body));
  }
  const err = (k: string) => (tried ? problems[k] ?? null : null);
  return (
    <Dialog open title={`Edit ${d.label}`} onClose={onClose} size="lg"
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" busy={busy} disabled={guard.clash} onClick={() => void go()}>Save</Button></>}>
      <div className="form">
        <GuardBanner g={guard} onReopen={onReopen} />
        {d.can.edit_lines ? (
          <section className="stack-sm">
            <h3 className="section-title">Lines</h3>
            <p className="cell-sub">Leave a quantity empty to take the line off this dispatch.</p>
            {tried && lineProblems[""] ? <p className="field-error">{lineProblems[""]}</p> : null}
            <ul className="plain-list">
              {d.part_lines.map((l) => {
                const id = `el-${l.sales_line_id}`;
                const e = tried ? lineProblems[l.sales_line_id] : null;
                return (
                  <li key={l.sales_line_id} className="edit-line">
                    <label htmlFor={id}><span className="cell-main">{l.product.name}</span><span className="cell-sub"> · up to {qty(l.available_qty, l.unit)}</span></label>
                    <input id={id} className="input input-num" inputMode="decimal" value={sel[l.sales_line_id] ?? ""} aria-invalid={e ? true : undefined}
                      aria-describedby={e ? `${id}-err` : undefined} onChange={(ev) => setSel((x) => ({ ...x, [l.sales_line_id]: ev.target.value }))} />
                    {e ? <span id={`${id}-err`} className="field-error">{e}</span> : null}
                  </li>
                );
              })}
            </ul>
          </section>
        ) : <p className="cell-sub">Lines change only while the dispatch is planned.</p>}
        <div className="form-row">
          <Field label="Planned date" error={err("planned_date")}>{(p) => <TextInput {...p} type="date" value={f.planned_date} onChange={set("planned_date")} />}</Field>
          <Field label="Transporter">{(p) => <TransporterSelect id={p.id} ws={d.company.id} value={f.transporter_id} onChange={(v) => setF((x) => ({ ...x, transporter_id: v }))} />}</Field>
          <Field label="Vehicle number">{(p) => <TextInput {...p} maxLength={30} value={f.vehicle_no} onChange={set("vehicle_no")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="LR number">{(p) => <TextInput {...p} maxLength={50} value={f.lr_no} onChange={set("lr_no")} />}</Field>
          <Field label="LR date" error={err("lr_date")}>{(p) => <TextInput {...p} type="date" value={f.lr_date} onChange={set("lr_date")} />}</Field>
          <Field label="Packages" error={err("packages")}>{(p) => <TextInput {...p} inputMode="numeric" value={f.packages} onChange={set("packages")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="Freight (₹)" error={err("freight")}>{(p) => <TextInput {...p} inputMode="decimal" value={f.freight} onChange={set("freight")} />}</Field>
          <Field label="Freight paid by">
            {(p) => (
              <Select {...p} value={f.freight_paid_by} onChange={(e) => setF((x) => ({ ...x, freight_paid_by: e.target.value as EditForm["freight_paid_by"] }))}>
                <option value="">Not set</option><option value="us">Us</option><option value="party">The party</option>
              </Select>
            )}
          </Field>
          <Field label="Weight">{(p) => <TextInput {...p} maxLength={100} value={f.weight_note} onChange={set("weight_note")} />}</Field>
        </div>
        <Field label="Ship to">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={500} value={f.ship_to} onChange={set("ship_to")} />}</Field>
        <Field label="Notes">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} value={f.notes} onChange={set("notes")} />}</Field>
      </div>
    </Dialog>
  );
}

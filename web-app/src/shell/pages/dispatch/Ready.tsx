// Ready to dispatch: lines of confirmed orders still to go, grouped by order part. Tick lines,
// adjust quantities, then Plan dispatch. Short stock never blocks; it is shown with how fresh
// the Tally copy is.

import { useEffect, useMemo, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Card, Dialog, EmptyState, Field, Loading, Select, TextInput } from "../../../ui/kit";
import { SearchBox, useDebounced } from "../../../ui/list";
import { dmy, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { todayIso } from "../money/shared";
import { newDocId, parseQty, qtyText } from "../sales/logic";
import { FreeStock } from "../sales/shared";
import { planInput, plannedDateProblem, selectAll, selectionProblems, type PlanForm, type Selection } from "./logic";
import { LoadError, TallyInvoiceChip, TransporterSelect } from "./shared";
import type { Dispatch, ReadyList, ReadyPart } from "./types";

export function Ready({ focusPart, onOpen, online }: { focusPart?: string; onOpen: (id: string) => void; online: boolean }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [invoiced, setInvoiced] = useState("");
  const [company, setCompany] = useState("");
  const [only, setOnly] = useState<string | undefined>(focusPart);
  const dq = useDebounced(q.trim());
  const qs = new URLSearchParams();
  if (dq) qs.set("q", dq);
  if (invoiced) qs.set("invoiced", invoiced);
  if (company) qs.set("workspace_id", company);
  const list = useLoad<ReadyList>(s.ws(`/dispatch/ready${qs.size ? `?${qs}` : ""}`));
  const [sel, setSel] = useState<Record<string, Selection>>({});
  const [planning, setPlanning] = useState<ReadyPart | null>(null);
  const seeded = useRef(false);

  // Opened from an order's "Plan dispatch": that part, with every line chosen.
  useEffect(() => {
    if (seeded.current || !focusPart || !list.data) return;
    seeded.current = true;
    const p = list.data.parts.find((x) => x.part_id === focusPart);
    if (p) setSel((m) => ({ ...m, [p.part_id]: selectAll(p.lines) }));
  }, [focusPart, list.data]);

  const parts = (list.data?.parts ?? []).filter((p) => !only || p.part_id === only);
  const viewOnly = parts.filter((p) => !p.can_create).length;
  const filtered = !!dq || !!invoiced || !!company;
  return (
    <div className="form">
      <p className="muted">Lines of confirmed orders not yet on a dispatch. Dispatch may go before the Tally invoice is made; each order says whether it is.</p>
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search party or order number" />
        <div className="filters">
          <label className="sr-only" htmlFor="ready-inv">Tally invoice</label>
          <Select id="ready-inv" value={invoiced} onChange={(e) => setInvoiced(e.target.value)}>
            <option value="">Invoiced or not</option>
            <option value="no">Tally invoice not made yet</option>
            <option value="yes">Tally invoice made</option>
          </Select>
          {s.sameOrg.length > 1 ? (
            <>
              <label className="sr-only" htmlFor="ready-co">Company</label>
              <Select id="ready-co" value={company} onChange={(e) => setCompany(e.target.value)}>
                <option value="">All companies</option>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
        </div>
      </div>
      {only ? (
        <Banner tone="info" action={<Button size="sm" onClick={() => setOnly(undefined)}>Show all orders</Button>}>
          {parts.length ? "Showing the order you came from." : "That order part has nothing left to dispatch, or your role cannot dispatch it."}
        </Banner>
      ) : null}
      {list.error && !list.data ? <LoadError what="ready lines" error={list.error} onRetry={() => void list.reload()} />
        : !list.data ? <Loading label="Loading lines ready to dispatch" />
        : !parts.length && !only ? (
          <EmptyState icon="dispatch" title={filtered ? "No order matches" : "Nothing waiting to dispatch"}>
            {filtered ? null : <p>Every confirmed order is fully on dispatches, or none is confirmed yet.</p>}
          </EmptyState>
        ) : (
          <>
            {list.error ? <Banner tone="warning" title="Could not refresh">{list.error}</Banner> : list.loading ? <p className="cell-sub" role="status">Refreshing…</p> : null}
            {list.data.truncated ? <Banner tone="info">Showing the oldest 500 order parts. Search or filter by company to see the rest.</Banner> : null}
            {viewOnly ? (
              <p className="cell-sub">
                {viewOnly === parts.length ? "Your role can see these lines but not plan dispatches." : `Your role can see but not plan dispatches for ${viewOnly} of these order parts.`}
              </p>
            ) : null}
            {parts.map((p) => (
              <ReadyCard key={p.part_id} p={p} sel={sel[p.part_id] ?? {}} focused={p.part_id === focusPart}
                onSel={(next) => setSel((m) => ({ ...m, [p.part_id]: next }))} onPlan={() => setPlanning(p)} online={online} />
            ))}
            <p className="muted">{parts.length} order part{parts.length === 1 ? "" : "s"}</p>
          </>
        )}
      {planning ? (
        <PlanDialog part={planning} sel={sel[planning.part_id] ?? {}} onClose={() => setPlanning(null)}
          onDone={(d) => (setSel((m) => ({ ...m, [planning.part_id]: {} })), setPlanning(null), onOpen(d.id))} />
      ) : null}
    </div>
  );
}

function ReadyCard({ p, sel, onSel, onPlan, focused, online }: { p: ReadyPart; sel: Selection; onSel: (s: Selection) => void; onPlan: () => void; focused: boolean; online: boolean }) {
  const s = useSession();
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (focused) ref.current?.scrollIntoView?.({ block: "start" });
  }, [focused]);
  const problems = useMemo(() => selectionProblems(p.lines, sel), [p.lines, sel]);
  const chosen = p.lines.filter((l) => l.sales_line_id in sel).length;
  const all = chosen === p.lines.length;
  const toggle = (id: string, remaining: number) => {
    const next = { ...sel };
    if (id in next) delete next[id];
    else next[id] = qtyText(remaining);
    onSel(next);
  };
  const openOrder = () => s.go("sales", `doc:${p.order.id}`);
  return (
    <div ref={ref}>
      <Card
        className="part-card ready-card"
        title={`${p.party.name}`}
        actions={<span className="badge-stack"><TallyInvoiceChip made={p.tally_invoice_made} numbers={p.tally_invoice_numbers} /></span>}
      >
        <p className="ready-meta cell-sub">
          <button type="button" className="link-btn mono" onClick={openOrder} aria-label={`Open order ${p.order.label}`}>{p.order.label}</button>
          <span>{dmy(p.order.doc_date)}</span>
          {p.company.name ? <span>{p.company.name}</span> : null}
          {p.salesperson?.name ? <span>Salesperson {p.salesperson.name}</span> : null}
        </p>
        {p.can_create ? (
          <div className="ready-all-phone">
            <Button size="sm" onClick={() => onSel(all ? {} : selectAll(p.lines))}>{all ? "Clear all lines" : "Choose all lines"}</Button>
          </div>
        ) : null}
        <div className="table-wrap doc-lines ready-lines">
          <table className="table table-compact">
            <thead>
              <tr>
                {p.can_create ? <th className="col-pick">
                  {p.can_create ? (
                    <label className="check"><input type="checkbox" checked={all} aria-label={`Choose every line of ${p.order.label}`}
                      ref={(el) => { if (el) el.indeterminate = chosen > 0 && !all; }}
                      onChange={() => onSel(all ? {} : selectAll(p.lines))} /><span className="sr-only">All</span></label>
                  ) : null}
                </th> : null}
                <th>Product</th>
                <th className="num-col">Ordered</th>
                <th className="num-col">On dispatches</th>
                <th className="num-col">Left</th>
                <th className="col-stock">Free stock</th>
                {p.can_create ? <th className="num-col">Dispatch now</th> : null}
              </tr>
            </thead>
            <tbody>
              {p.lines.map((l) => {
                const on = l.sales_line_id in sel;
                const err = problems[l.sales_line_id];
                const inputId = `rq-${l.sales_line_id}`;
                return (
                  <tr key={l.sales_line_id} className={on ? "row-on" : undefined}>
                    {p.can_create ? (
                      <td className="col-pick">
                        <label className="check"><input type="checkbox" checked={on} onChange={() => toggle(l.sales_line_id, l.remaining_qty)} aria-label={`Choose ${l.product.name}`} /><span className="ready-pick-text">Choose</span></label>
                      </td>
                    ) : null}
                    <td className="line-cell-product">
                      <div className="cell-main">{l.product.name}</div>
                      {l.product.tally_item && l.product.tally_item !== l.product.name ? <div className="cell-sub">Tally: {l.product.tally_item}</div> : null}
                    </td>
                    <td className="num num-col" data-label="Ordered"><span className="qty-free">{qty(l.qty, l.unit)}{l.free_qty ? <span className="cell-sub"> +{qty(l.free_qty)} free</span> : null}</span></td>
                    <td className="num num-col" data-label="On dispatches">
                      {l.planned_qty + l.dispatched_qty ? qty(l.planned_qty + l.dispatched_qty) : "—"}
                      {l.dispatched_qty ? <div className="cell-sub">{qty(l.dispatched_qty)} sent</div> : null}
                    </td>
                    <td className="num num-col cell-main" data-label="Left">{qty(l.remaining_qty, l.unit)}</td>
                    <td className="col-stock" data-label="Free stock"><FreeStock f={l.free_stock} unit={l.unit} want={l.remaining_qty} /></td>
                    {p.can_create ? <td className="num-col" data-label="Dispatch now">
                      {on ? (
                        <span className="ready-qty">
                          <label className="sr-only" htmlFor={inputId}>Quantity of {l.product.name} to dispatch</label>
                          <input id={inputId} className="input input-num" inputMode="decimal" value={sel[l.sales_line_id] ?? ""} aria-invalid={err ? true : undefined}
                            aria-describedby={err ? `${inputId}-err` : undefined} onChange={(e) => onSel({ ...sel, [l.sales_line_id]: e.target.value })} />
                          {err ? <span id={`${inputId}-err`} className="field-error">{err}</span> : null}
                        </span>
                      ) : <span className="muted">—</span>}
                    </td> : null}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        {p.can_create ? (
          <div className="ready-foot">
            <span className="cell-sub" role="status">{chosen ? `${chosen} of ${p.lines.length} line${p.lines.length === 1 ? "" : "s"} chosen` : "Tick the lines going on one dispatch."}</span>
            <Button variant="primary" icon="dispatch" disabled={!chosen || Object.keys(problems).length > 0 || !online} onClick={onPlan}>Plan dispatch</Button>
          </div>
        ) : null}
      </Card>
    </div>
  );
}

function PlanDialog({ part, sel, onClose, onDone }: { part: ReadyPart; sel: Selection; onClose: () => void; onDone: (d: Dispatch) => void }) {
  const s = useSession();
  const today = todayIso();
  const [id] = useState(newDocId);
  const [f, setF] = useState<PlanForm>({ planned_date: today, transporter_id: "", vehicle_no: "", ship_to: part.ship_to ?? "", notes: "" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tried, setTried] = useState(false);
  const dateErr = plannedDateProblem(f.planned_date, today);
  const lines = part.lines.filter((l) => l.sales_line_id in sel);
  async function save() {
    setTried(true);
    if (dateErr) return;
    setBusy(true);
    setError(null);
    try {
      onDone(await bridge.api<Dispatch>("POST", s.ws("/dispatch"), planInput(part, sel, f, id)));
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  const set = (k: keyof PlanForm) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));
  return (
    <Dialog open title={`Plan dispatch · ${part.order.label}`} onClose={onClose} size="lg"
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" icon="dispatch" busy={busy} onClick={() => void save()}>Plan dispatch</Button></>}>
      <div className="form">
        {error ? <Banner tone="danger" title="Not planned">{error}</Banner> : null}
        <p>{part.party.name}{part.company.name ? ` · ${part.company.name}` : ""}</p>
        {!part.tally_invoice_made ? <Banner tone="warning">Tally invoice not made yet. You can still dispatch; the accountant links the invoice later.</Banner> : null}
        <ul className="plain-list plan-lines">
          {lines.map((l) => (
            <li key={l.sales_line_id} className="kv-row"><span>{l.product.name}</span><span className="num cell-main">{qty(parseQty(sel[l.sales_line_id] ?? "") ?? 0, l.unit)}</span></li>
          ))}
        </ul>
        <div className="form-row">
          <Field label="Planned date" required error={tried ? dateErr : null}>
            {(p) => <TextInput {...p} type="date" value={f.planned_date} onChange={set("planned_date")} />}
          </Field>
          <Field label="Transporter" hint="Add transporters on the Transporters tab.">
            {(p) => <TransporterSelect id={p.id} ws={part.company.id} value={f.transporter_id} onChange={(v) => setF((x) => ({ ...x, transporter_id: v }))} />}
          </Field>
          <Field label="Vehicle number">
            {(p) => <TextInput {...p} maxLength={30} value={f.vehicle_no} onChange={set("vehicle_no")} placeholder="KA 09 AB 1234" />}
          </Field>
        </div>
        <Field label="Ship to" hint={part.ship_to ? "The party's address; change it for another site." : undefined}>
          {(p) => <textarea {...p} className="input textarea" rows={2} maxLength={500} value={f.ship_to} onChange={set("ship_to")} />}
        </Field>
        <Field label="Notes">
          {(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} value={f.notes} onChange={set("notes")} />}
        </Field>
      </div>
    </Dialog>
  );
}

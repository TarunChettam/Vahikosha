// One sales document: each company's part with its lines, totals, why it waits for approval,
// its history, the buttons this person may press, and the Tally invoices linked to it.
// Nothing here writes to Tally.

import { useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Icon, Loading, PageHeader, TextInput, formatDateTime } from "../../../ui/kit";
import { dmy, percent, qty, rupees } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { inr } from "../money/shared";
import { KIND, historyText, reasonText, replacedLabel } from "./logic";
import { FreeStock, Money, ProgressBadge, StatusBadge } from "./shared";
import type { Doc, DocPart, Invoices } from "./types";
import { cancelBlockedBy, lineDispatch, liveInvoiceNumbers, undeliveredCount } from "../dispatch/logic";
import { DispatchProgressBadge, DsStatusBadge, TallyInvoiceChip } from "../dispatch/shared";
import { Attachments, FilesBadge } from "../attachments/Attachments";

type Act = "submit" | "approve" | "convert_quotation" | "convert_order" | "revise" | "lose" | "cancel" | "receive" | "close";

const ASK: Partial<Record<Act, { title: string; label: string; field?: string; required?: boolean; text: string; danger?: boolean }>> = {
  approve: { title: "Approve this order", label: "Approve order", field: "Note (optional)", text: "The order is confirmed with the reasons above noted in its history." },
  lose: { title: "Mark this enquiry lost", label: "Mark lost", field: "Why it was lost", required: true, text: "It stays in the list as lost, with your reason." },
  cancel: { title: "Cancel this document", label: "Cancel it", field: "Why", required: true, danger: true, text: "It stays in the list as cancelled, with your reason. It is never deleted." },
  convert_quotation: { title: "Make a quotation from this enquiry", label: "Make quotation", text: "A new draft quotation is made with the same parties and products. The enquiry is marked as quoted." },
  convert_order: { title: "Make an order from this quotation", label: "Make order", text: "A new draft order is made with the same lines and prices. The quotation is marked as accepted." },
  revise: { title: "Revise this quotation", label: "Make revision", text: "A new revision is made as a draft to change; this one stays as it was, marked as replaced." },
  close: { title: "Close it", label: "Close", text: "Nothing more is expected on it. Linked Tally invoices stay linked." },
};

export function DocPage({ id, onBack, onOpen, onEdit }: { id: string; onBack: () => void; onOpen: (id: string) => void; onEdit: (d: Doc) => void }) {
  const s = useSession();
  const doc = useLoad<Doc>(s.ws(`/sales/docs/${id}`));
  const [asking, setAsking] = useState<Act | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState<Act | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (doc.error && !doc.data) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onBack}>Sales & Orders</Button></div>
        <Banner tone="danger" title="Could not open this document" action={<Button size="sm" icon="refresh" onClick={() => void doc.reload()}>Try again</Button>}>{doc.error}</Banner>
      </div>
    );
  }
  if (!doc.data) return <Loading label="Opening" />;
  const d = doc.data;
  const c = d.can;

  async function act(a: Act, body: Record<string, unknown> = {}) {
    setBusy(a);
    setError(null);
    const path = a.startsWith("convert") ? "convert" : a;
    const extra = a === "convert_quotation" ? { to: "quotation" } : a === "convert_order" ? { to: "order" } : {};
    try {
      const out = await bridge.api<Doc>("POST", s.ws(`/sales/docs/${d.id}/${path}`), { version: d.version, ...extra, ...body });
      setAsking(null);
      setText("");
      if (out.id !== d.id) onOpen(out.id);
      else doc.setData(out);
    } catch (e) {
      setError((e as Error).message);
      // Refused (someone else changed it, or its dispatches block it): show the latest.
      void doc.reload();
    } finally {
      setBusy(null);
    }
  }

  const ask = asking ? ASK[asking] : null;
  const totals = d.totals;
  const subtitle = [
    dmy(d.doc_date),
    d.valid_until ? `valid to ${dmy(d.valid_until)}` : null,
    d.salesperson?.name ? `Salesperson ${d.salesperson.name}` : null,
    `made by ${d.created_by.name}`,
  ].filter(Boolean).join(" · ");
  return (
    <div className="page">
      <div><Button icon="back" variant="ghost" onClick={onBack}>Sales & Orders</Button></div>
      <PageHeader
        title={`${KIND[d.kind].one} ${d.label}`}
        subtitle={subtitle}
        actions={
          <>
            {c.edit ? <Button icon="edit" onClick={() => onEdit(d)}>Edit</Button> : null}
            {c.revise ? <Button icon="history" onClick={() => setAsking("revise")}>Revise</Button> : null}
            {c.convert_to_quotation ? <Button icon="quotation" onClick={() => setAsking("convert_quotation")}>Make quotation</Button> : null}
            {c.convert_to_order ? <Button icon="sales-order" onClick={() => setAsking("convert_order")}>Make order</Button> : null}
            {c.lose ? <Button onClick={() => setAsking("lose")}>Mark lost</Button> : null}
            {c.receive ? <Button icon="inventory" busy={busy === "receive"} onClick={() => void act("receive")}>Goods received</Button> : null}
            {c.close ? <Button icon="approve" onClick={() => setAsking("close")}>Close</Button> : null}
            {c.cancel ? <Button variant="ghost" onClick={() => setAsking("cancel")}>Cancel</Button> : null}
            {c.submit ? <Button variant="primary" icon="forward" busy={busy === "submit"} onClick={() => void act("submit")}>{d.kind === "order" ? "Submit order" : d.kind === "quotation" ? "Mark sent" : "Submit return"}</Button> : null}
            {c.approve ? <Button variant="primary" icon="approve" onClick={() => setAsking("approve")}>Approve</Button> : null}
          </>
        }
      />
      <div className="badge-stack">
        <StatusBadge status={d.status} expired={d.expired} replaced={replacedLabel(d.replaced_by?.id, d.replaced_by?.label)} />
        <ProgressBadge p={d.progress} status={d.status} />
        <DispatchProgressBadge p={d.dispatch_progress} status={d.status} />
        {d.offline ? <Badge tone="info">Made on a phone offline</Badge> : null}
        {d.parts.length > 1 ? <Badge>{d.parts.length} companies</Badge> : null}
        <FilesBadge count={d.attachments_count} />
      </div>
      {d.kind === "order" && d.status === "confirmed" && !c.cancel && s.can("sales", "approve") && cancelBlockedBy(d.parts) ? (
        <p className="cell-sub info-note"><Icon name="status-info" size={16} /> Cannot be cancelled: {cancelBlockedBy(d.parts)}</p>
      ) : null}
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {doc.error ? <Banner tone="warning" title="Could not refresh">{doc.error}</Banner> : null}
      {d.status === "waiting_approval" ? (
        <Banner tone="warning" title="Waiting for approval" action={c.approve ? <Button size="sm" variant="primary" icon="approve" onClick={() => setAsking("approve")}>Approve</Button> : undefined}>
          <ul className="reason-list">{d.approval_reasons.map((r, i) => <li key={i}>{reasonText(r)}</li>)}</ul>
          {!c.approve ? (
            <p className="cell-sub">
              {s.can("sales", "approve") || d.hidden_parts > 0
                ? "Approving needs someone who can open every company on this order (the Owner, or an Accountant in all of them)."
                : "The Owner or an Accountant approves it. Nothing is needed from you."}
            </p>
          ) : null}
        </Banner>
      ) : null}
      {d.approved_by ? <Banner tone="success">Approved by {d.approved_by.name} on {formatDateTime(d.approved_at)}{d.approval_note ? `: ${d.approval_note}` : ""}.</Banner> : null}
      {d.expired ? <Banner tone="warning">This quotation's validity ended on {dmy(d.valid_until)}. Revise it to send new prices.</Banner> : null}
      {d.replaced_by ? (
        <Banner tone="info" action={d.replaced_by.visible !== false ? <Button size="sm" onClick={() => onOpen(d.replaced_by!.id)}>Open {d.replaced_by.label}</Button> : undefined}>
          {d.replaced_by.visible === false ? "Continued as another document your role does not show." : d.kind === "quotation" && d.replaced_by.kind === "quotation" ? "Replaced by a newer revision." : `Continued as ${d.replaced_by.label}.`}
        </Banner>
      ) : null}
      {d.source ? (
        d.source.visible === false || !d.source.kind ? <p className="cell-sub">Made from a document your role does not show.</p>
          : <p className="cell-sub">Made from <button type="button" className="link-btn" onClick={() => onOpen(d.source!.id)}>{KIND[d.source.kind].one} {d.source.label}</button></p>
      ) : null}
      {d.cancel_reason ? <Banner tone="info" title={d.status === "lost" ? "Lost" : "Cancelled"}>{d.cancel_reason}{d.cancelled_by ? ` · ${d.cancelled_by.name}, ${formatDateTime(d.cancelled_at)}` : ""}</Banner> : null}
      {d.received_by ? <p className="cell-sub">Goods received by {d.received_by.name} on {formatDateTime(d.received_at)}.</p> : null}
      {d.hidden_parts ? <Banner tone="info">{d.hidden_parts} more compan{d.hidden_parts === 1 ? "y's part is" : "ies' parts are"} on this document that your role does not show.</Banner> : null}
      {d.kind === "return" && d.return_reason ? <Card title="Why it is returned"><p>{d.return_reason}</p></Card> : null}

      {d.parts.length === 0 ? <EmptyState icon={KIND[d.kind].icon} title="No company part you can see" /> : d.parts.map((p) => <PartCard key={p.id} p={p} d={d} />)}

      {totals && d.parts.length > 1 ? (
        <Card title="Totals, all companies">
          <dl className="kv totals-kv">
            <dt>Before GST</dt><dd className="num">{inr(totals.before_gst)}</dd>
            <dt>GST</dt><dd className="num">{inr(totals.gst)}</dd>
            <dt>With GST</dt><dd className="num cell-main">{inr(totals.with_gst)}</dd>
          </dl>
        </Card>
      ) : !totals && d.parts.length ? <p className="cell-sub">Prices are not shown for your role.</p> : null}

      {d.notes ? <Card title="Notes"><p className="pre-wrap">{d.notes}</p></Card> : null}

      <DocFiles d={d} onCount={() => void doc.reload()} />

      {(d.kind === "order" || d.kind === "return") && !["draft", "cancelled"].includes(d.status) ? <InvoicesPanel key={`${d.status}|${d.version}`} doc={d} onChanged={() => void doc.reload()} /> : null}

      <Card title="History">
        {d.history.length ? (
          <ol className="timeline">
            {d.history.map((h, i) => (
              <li key={i}>
                <span className="timeline-icon"><Icon name="history" size={16} /></span>
                <div>
                  <div className="cell-main">{historyText(h.action, h.detail)}</div>
                  <div className="cell-sub">{h.by ?? "Vahikosha"} · {formatDateTime(h.at)}</div>
                </div>
              </li>
            ))}
          </ol>
        ) : <p className="muted">No history yet.</p>}
      </Card>

      {asking && ask ? (
        <Dialog open title={ask.title} onClose={() => (setAsking(null), setText(""), setError(null))}
          footer={<>
            <Button variant="ghost" onClick={() => (setAsking(null), setText(""))}>Back</Button>
            <Button variant={ask.danger ? "danger" : "primary"} busy={busy === asking} disabled={ask.required && !text.trim()}
              onClick={() => void act(asking, ask.field ? (asking === "approve" ? { note: text.trim() || null } : { reason: text.trim() }) : {})}>{ask.label}</Button>
          </>}>
          <div className="form">
            {error ? <Banner tone="danger">{error}</Banner> : null}
            {asking === "approve" && d.approval_reasons.length ? <ul className="reason-list">{d.approval_reasons.map((r, i) => <li key={i}>{reasonText(r)}</li>)}</ul> : null}
            {(asking === "close" || asking === "cancel") && undeliveredCount(d.parts) > 0 ? (
              <Banner tone="warning">
                {undeliveredCount(d.parts)} dispatch{undeliveredCount(d.parts) === 1 ? " is" : "es are"} planned, packed or on the way.{" "}
                {asking === "close" ? "Closing the order does not cancel them; finish or cancel them on the Dispatch page." : "Cancel or finish them first; the order cannot be cancelled while goods are on their way or delivered."}
              </Banner>
            ) : null}
            <p>{ask.text}</p>
            {ask.field ? <Field label={ask.field} required={ask.required}>{(fp) => <TextInput {...fp} value={text} maxLength={300} autoFocus onChange={(e) => setText(e.target.value)} />}</Field> : null}
          </div>
        </Dialog>
      ) : null}
    </div>
  );
}

function PartCard({ p, d }: { p: DocPart; d: Doc }) {
  const s = useSession();
  const order = d.kind === "order";
  const showStock = order && ["draft", "waiting_approval", "confirmed"].includes(d.status);
  const showInvoiced = order && ["confirmed", "closed"].includes(d.status);
  const pd = order ? p.dispatch ?? null : null;
  const showDispatch = !!pd && (["confirmed", "closed"].includes(d.status) || pd.dispatches.length > 0);
  return (
    <Card
      title={p.company.name ?? "Company"}
      actions={<span className="cell-sub">Party: <button type="button" className="link-btn" onClick={() => p.company.id === s.workspaceId ? s.openParty(p.party.id) : s.openCompany(p.company.id, "parties", { party: p.party.id })}>{p.party.name}</button></span>}
      className="part-card"
    >
      {d.kind === "return" && p.invoice ? (
        p.invoice.missing || !p.invoice.number ? (
          <p className="cell-sub part-invoice"><Icon name="status-warning" size={16} /> Tally invoice no longer found in Tally data.</p>
        ) : (
          <p className="part-invoice">
            <Icon name="sales-invoice" size={16} /> Goods came on Tally invoice <span className="cell-main">{p.invoice.number}</span>
            {p.invoice.date ? `, ${longDate(p.invoice.date)}` : ""}{p.invoice.amount_paise != null ? `, ${inr(Math.abs(p.invoice.amount_paise))}` : ""}
          </p>
        )
      ) : d.kind === "return" ? <p className="cell-sub part-invoice">No Tally invoice chosen.</p> : null}
      <div className="table-wrap doc-lines">
        <table className="table table-compact">
          <thead>
            <tr>
              <th>Product</th>
              <th className="num-col">Quantity</th>
              {p.sees_prices ? <><th className="num-col">Rate</th><th className="num-col col-gst">GST</th><th className="num-col">Amount</th></> : null}
              {showInvoiced ? <th className="num-col">Invoiced</th> : null}
              {showDispatch ? <th className="num-col">Dispatched</th> : null}
              {showStock ? <th className="col-stock">Free stock</th> : null}
            </tr>
          </thead>
          <tbody>
            {p.lines.length === 0 ? <tr><td colSpan={7} className="muted">No products on this part.</td></tr> : p.lines.map((l) => (
              <tr key={l.id}>
                <td className="line-cell-product">
                  <div className="cell-main">{l.product.name}</div>
                  {l.scheme_text ? <div className="cell-sub">{l.scheme_text}</div> : null}
                  {l.price_changed ? (
                    <div className="cell-sub"><Badge tone={l.phone_price ? "warning" : "info"}>{l.phone_price ? "Price from the phone's copy" : "Price changed"}</Badge> {l.price_reason ?? "No reason given"}{l.price_changed_by?.name ? ` · ${l.price_changed_by.name}` : ""}</div>
                  ) : null}
                  {l.note ? <div className="cell-sub">{l.note}</div> : null}
                </td>
                <td className="num num-col" data-label="Quantity"><span className="qty-free">{qty(l.qty, l.unit)}{l.free_qty ? <span className="cell-sub"> +{qty(l.free_qty)} free</span> : null}</span></td>
                {p.sees_prices ? (
                  <>
                    <td className="num num-col" data-label="Rate">
                      <Money paise={l.rate_paise} />
                      <div className="cell-sub">{l.gst_mode === "with" ? "with GST" : "before GST"}{l.discount_bp ? ` · ${percent(l.discount_bp)} off` : ""}</div>
                      {l.price_changed && l.list_rate_paise != null && l.list_rate_paise !== l.rate_paise ? <div className="cell-sub">List {rupees(l.list_rate_paise)}</div> : null}
                    </td>
                    <td className="num num-col col-gst" data-label="GST">{percent(l.gst_rate_bp)}</td>
                    <td className="num num-col" data-label="Amount"><Money paise={l.amount_paise} /></td>
                  </>
                ) : null}
                {showInvoiced ? <td className="num num-col" data-label="Invoiced">{qty(l.invoiced_qty)}{l.remaining_qty ? <div className="cell-sub">{qty(l.remaining_qty)} left</div> : null}</td> : null}
                {showDispatch ? <DispatchCell q={lineDispatch(pd, l.id)} /> : null}
                {showStock ? <td className="col-stock" data-label="Free stock"><FreeStock f={l.free_stock} unit={l.unit} want={d.status === "confirmed" ? l.remaining_qty : l.qty + l.free_qty} /></td> : null}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {p.totals ? (
        <p className="part-totals num">
          <span>Before GST {inr(p.totals.before_gst)}</span><span>GST {inr(p.totals.gst)}</span><span className="cell-main">With GST {inr(p.totals.with_gst)}</span>
        </p>
      ) : null}
      {showDispatch && pd ? <PartDispatchSection p={p} pd={pd} /> : null}
    </Card>
  );
}

/** Per line: dispatched (left the warehouse), delivered, and what is only planned. */
function DispatchCell({ q }: { q: ReturnType<typeof lineDispatch> }) {
  return (
    <td className="num num-col" data-label="Dispatched">
      {q.dispatched ? qty(q.dispatched) : "—"}
      {q.delivered ? <div className="cell-sub">{qty(q.delivered)} delivered</div> : null}
      {q.planned ? <div className="cell-sub">{qty(q.planned)} planned</div> : null}
    </td>
  );
}

/** The part's dispatches and the Plan dispatch button (shown only when the server says can_plan). */
function PartDispatchSection({ p, pd }: { p: DocPart; pd: NonNullable<DocPart["dispatch"]> }) {
  const s = useSession();
  const canOpen = s.can("dispatch");
  return (
    <section className="part-dispatch stack-sm" aria-label={`Dispatch for ${p.party.name}`}>
      <div className="part-dispatch-head">
        <h3 className="section-title"><Icon name="dispatch" size={20} /> Dispatch</h3>
        <TallyInvoiceChip made={p.tally_invoice_made} numbers={liveInvoiceNumbers(p.links)} />
        <span className="topbar-spacer" />
        {pd.can_plan ? <Button size="sm" variant="primary" icon="dispatch" onClick={() => s.go("dispatch", `plan:${p.id}`)}>Plan dispatch</Button> : null}
      </div>
      {pd.dispatches.length ? (
        <ul className="plain-list">
          {pd.dispatches.map((x) => (
            <li key={x.id} className="link-row">
              {canOpen ? <button type="button" className="link-btn mono" onClick={() => s.go("dispatch", `ds:${x.id}`)}>{x.label}</button> : <span className="mono cell-main">{x.label}</span>}
              <DsStatusBadge status={x.status} />
              <span className="num">
                {x.status === "delivered" && x.delivered_on ? `Delivered ${dmy(x.delivered_on)}` : x.dispatch_date ? `Dispatched ${dmy(x.dispatch_date)}` : x.planned_date ? `Planned for ${dmy(x.planned_date)}` : ""}
              </span>
              {x.transporter?.name || x.vehicle_no ? <span className="cell-sub">{[x.transporter?.name, x.vehicle_no].filter(Boolean).join(" · ")}</span> : null}
              {x.lr_no ? <span className="cell-sub">LR {x.lr_no}</span> : null}
              {x.freight_paise != null ? <span className="cell-sub">Freight {inr(x.freight_paise)}{x.freight_paid_by ? `, paid by ${x.freight_paid_by === "us" ? "us" : "the party"}` : ""}</span> : null}
            </li>
          ))}
        </ul>
      ) : <p className="muted">No dispatch yet.</p>}
    </section>
  );
}

function InvoicesPanel({ doc, onChanged }: { doc: Doc; onChanged: () => void }) {
  const s = useSession();
  const inv = useLoad<Invoices>(s.ws(`/sales/docs/${doc.id}/invoices`));
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const word = doc.kind === "return" ? "credit note" : "invoice";
  async function decide(part_id: string, voucher_guid: string, decision: "confirm" | "reject") {
    setBusy(`${voucher_guid}|${decision}`);
    setError(null);
    try {
      inv.setData(await bridge.api<Invoices>("POST", s.ws(`/sales/docs/${doc.id}/invoices`), { part_id, voucher_guid, decision }));
      onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }
  return (
    <Card title={`Tally ${word}s`}>
      <div className="form">
        <p className="cell-sub">{doc.kind === "return" ? "Credit notes" : "Invoices"} are made in Tally by the accountant. Vahikosha suggests the matching ones; a person confirms each link.</p>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        {inv.error ? <Banner tone="danger" action={<Button size="sm" icon="refresh" onClick={() => void inv.reload()}>Try again</Button>}>{inv.error}</Banner> : !inv.data ? <Loading label={`Loading Tally ${word}s`} /> : inv.data.parts.map((p) => (
          <section key={p.part_id} className="stack-sm">
            <h3 className="section-title">{p.company.name} · {p.party.name}</h3>
            {p.links.length ? (
              <ul className="plain-list">
                {p.links.map((l) => (
                  <li key={l.voucher_guid} className="link-row">
                    <Icon name="link" size={16} />
                    <span className="cell-main">{l.voucher_type} {l.number ?? ""}</span>
                    <span className="num">{dmy(l.date)}</span>
                    {l.amount_paise != null ? <span className="num">{inr(Math.abs(l.amount_paise))}</span> : null}
                    {l.removed_in_tally ?? l.deleted_in_tally ? <Badge tone="warning">{l.cancelled_in_tally ? "Cancelled in Tally" : "Not in the Tally copy any more"}</Badge> : null}
                    <span className="cell-sub">linked by {l.confirmed_by ?? "someone"}, {formatDateTime(l.confirmed_at)}</span>
                    {p.can_decide ? <Button size="sm" variant="ghost" busy={busy === `${l.voucher_guid}|reject`} onClick={() => void decide(p.part_id, l.voucher_guid, "reject")}>Unlink</Button> : null}
                  </li>
                ))}
              </ul>
            ) : null}
            {!p.links.some((l) => !(l.removed_in_tally ?? l.deleted_in_tally)) ? <p className="muted">Tally {word} not made yet.{p.links.length ? " The linked one is no longer in Tally, so it is not counted." : ""}</p> : null}
            {!p.ledger ? <p className="cell-sub">This party is not linked to a Tally ledger, so no {word} can be suggested.</p> : null}
            {p.can_decide && p.suggestions.length ? (
              <div className="suggest">
                <h4 className="field-label">Link Tally {word}s</h4>
                <ul className="plain-list">
                  {p.suggestions.map((g) => (
                    <li key={g.voucher_guid} className="suggest-row">
                      <div>
                        <div className="cell-main">{g.voucher_type} {g.number ?? ""} · <span className="num">{dmy(g.date)}</span> · <span className="num">{inr(Math.abs(g.amount_paise))}</span></div>
                        <div className="cell-sub">
                          {g.matching_products ? `${g.matching_products} product${g.matching_products === 1 ? "" : "s"} match` : "No product matches"} · {g.items.slice(0, 3).map((i) => `${i.item} ${qty(i.qty, i.unit)}`).join(", ")}{g.items.length > 3 ? ` and ${g.items.length - 3} more` : ""}
                        </div>
                      </div>
                      <div className="filters">
                        <Button size="sm" variant="primary" icon="link" busy={busy === `${g.voucher_guid}|confirm`} onClick={() => void decide(p.part_id, g.voucher_guid, "confirm")}>Confirm</Button>
                        <Button size="sm" variant="ghost" busy={busy === `${g.voucher_guid}|reject`} onClick={() => void decide(p.part_id, g.voucher_guid, "reject")}>Not this one</Button>
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            ) : p.can_decide && p.ledger && !p.links.some((l) => !(l.removed_in_tally ?? l.deleted_in_tally)) ? <p className="cell-sub">No matching Tally {word} found yet.</p> : null}
            {p.rejected?.length ? (
              <details className="rejected">
                <summary>Not this one ({p.rejected.length})</summary>
                <ul className="plain-list">
                  {p.rejected.map((r) => (
                    <li key={r.voucher_guid} className="suggest-row">
                      <div>
                        <div className="cell-main">{r.number ?? "Voucher"}{r.date ? <> · <span className="num">{dmy(r.date)}</span></> : null}{r.amount_paise != null ? <> · <span className="num">{inr(Math.abs(r.amount_paise))}</span></> : null}</div>
                        <div className="cell-sub">Marked not this one by {r.decided_by_name ?? "someone"}, {formatDateTime(r.decided_at)}</div>
                      </div>
                      {p.can_decide ? <Button size="sm" icon="link" busy={busy === `${r.voucher_guid}|confirm`} onClick={() => void decide(p.part_id, r.voucher_guid, "confirm")}>Link it after all</Button> : null}
                    </li>
                  ))}
                </ul>
              </details>
            ) : null}
          </section>
        ))}
        {inv.data ? <p className="cell-sub">{inv.data.freshness_note}</p> : null}
      </div>
    </Card>
  );
}

/** "2026-11-12" -> "12 Nov 2026". */
function longDate(iso: string) {
  const d = new Date(`${iso}T00:00:00`);
  return Number.isNaN(d.getTime()) ? dmy(iso) : new Intl.DateTimeFormat("en-IN", { day: "numeric", month: "short", year: "numeric" }).format(d);
}

/**
 * Files on the document, kept per company of its parts (photos of a signed order copy, a return's
 * damaged goods). One section per company this person sees a part of; files never go into Tally.
 */
function DocFiles({ d, onCount }: { d: Doc; onCount: () => void }) {
  const seen = new Set<string>();
  const companies = d.parts.filter((p) => p.attachments_count !== null && !seen.has(p.company.id) && seen.add(p.company.id));
  if (!companies.length) return null;
  const many = companies.length > 1;
  return (
    <>
      {companies.map((p) => (
        <Attachments key={p.company.id} frame="card" kind="sales_doc" targetId={d.id} ws={p.company.id}
          title={many ? `Files · ${p.company.name ?? "Company"}` : "Files"}
          emptyText={d.kind === "return" ? "No files yet. Add photos of the returned goods or the bill." : undefined}
          onCount={(n) => { if (n !== (p.attachments_count ?? 0)) onCount(); }} />
      ))}
    </>
  );
}

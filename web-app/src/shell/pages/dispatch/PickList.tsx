// Pick lists: what to take from the shelves, for the planned and packed dispatches of one day or
// for dispatches chosen in the list. Totals per product first, then each dispatch with a box to
// tick on paper. Printed with the browser's Print (print CSS hides the app around it).

import { useState } from "react";
import { Banner, Button, Card, EmptyState, Field, Loading, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { dmy, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { todayIso } from "../money/shared";
import { FreeStock } from "../sales/shared";
import { DsStatusBadge, LoadError, TallyInvoiceChip } from "./shared";
import type { PickList } from "./types";

/** The Pick lists tab: choose a day. */
export function PickLists({ onShow }: { onShow: (p: { date: string }) => void }) {
  const [date, setDate] = useState(todayIso());
  return (
    <div className="form">
      <Card title="Pick list for a day">
        <div className="form">
          <p className="cell-sub">Every planned or packed dispatch planned for the day, with totals per product. To print chosen dispatches instead, tick them on the Dispatches tab.</p>
          <div className="pick-day">
            <Field label="Planned date">{(p) => <TextInput {...p} type="date" value={date} onChange={(e) => setDate(e.target.value)} />}</Field>
            <Button variant="primary" icon="print" disabled={!date} onClick={() => onShow({ date })}>Open pick list</Button>
          </div>
        </div>
      </Card>
    </div>
  );
}

export function PickListPage({ date, ids, onBack, onOpen }: { date?: string; ids?: string[]; onBack: () => void; onOpen: (id: string) => void }) {
  const s = useSession();
  const [company, setCompany] = useState("");
  const qs = new URLSearchParams();
  if (ids?.length) qs.set("ids", ids.join(","));
  else if (date) qs.set("date", date);
  if (company && !ids?.length) qs.set("workspace_id", company);
  const pl = useLoad<PickList>(s.ws(`/dispatch/picklist?${qs}`));
  const d = pl.data;
  const many = new Set(d?.dispatches.map((x) => x.company.id) ?? []).size > 1;
  const title = ids?.length ? (ids.length === 1 && d?.dispatches[0] ? `Pick list · ${d.dispatches[0].label}` : `Pick list · ${ids.length} dispatches`) : `Pick list · ${dmy(date)}`;
  return (
    <div className="page picklist-page">
      <div className="no-print picklist-tools">
        <Button icon="back" variant="ghost" onClick={onBack}>Back</Button>
        <span className="topbar-spacer" />
        {!ids?.length && s.sameOrg.length > 1 ? (
          <>
            <label className="sr-only" htmlFor="pl-co">Company</label>
            <Select id="pl-co" value={company} onChange={(e) => setCompany(e.target.value)}>
              <option value="">All companies</option>
              {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
            </Select>
          </>
        ) : null}
        <Button variant="primary" icon="print" disabled={!d?.dispatches.length} onClick={() => window.print()}>Print</Button>
      </div>
      <header className="picklist-head">
        <h1 className="page-title">{title}</h1>
        {d ? <p className="cell-sub">Made {formatDateTime(d.generated_at)} · free stock is from the Tally copy; check the badge for how fresh it is.</p> : null}
      </header>
      {pl.error && !d ? <LoadError what="the pick list" error={pl.error} onRetry={() => void pl.reload()} />
        : !d ? <Loading label="Making the pick list" />
        : !d.dispatches.length ? (
          <EmptyState icon="dispatch" title="Nothing to pick">
            <p>{ids?.length ? "None of the chosen dispatches has lines." : "No dispatch is planned or packed for that day."}</p>
          </EmptyState>
        ) : (
          <>
            {pl.error ? <Banner tone="warning" title="Could not refresh">{pl.error}</Banner> : null}
            <section className="picklist-section">
              <h2 className="section-title">Totals to pick</h2>
              <div className="table-wrap">
                <table className="table table-compact picklist-table">
                  <thead><tr><th>Product</th>{many ? <th>Company</th> : null}<th className="num-col">Quantity</th><th className="col-stock">Free stock</th></tr></thead>
                  <tbody>
                    {d.totals.map((t) => (
                      <tr key={`${t.company.id}|${t.product.id}`}>
                        <td><span className="cell-main">{t.product.name}</span>{t.product.tally_item && t.product.tally_item !== t.product.name ? <div className="cell-sub">Tally: {t.product.tally_item}</div> : null}</td>
                        {many ? <td>{t.company.name}</td> : null}
                        <td className="num num-col cell-main">{qty(t.qty, t.unit)}</td>
                        <td className="col-stock"><FreeStock f={t.free_stock} unit={t.unit} want={t.qty} /></td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </section>
            {d.dispatches.map((x) => (
              <section key={x.id} className="picklist-section picklist-ds">
                <div className="picklist-ds-head">
                  <h2 className="section-title">
                    <button type="button" className="link-btn mono no-print-link" onClick={() => onOpen(x.id)}>{x.label}</button>
                    <span className="print-only mono">{x.label}</span>
                    <span>{x.party.name}</span>
                  </h2>
                  <span className="badge-stack"><DsStatusBadge status={x.status} />{!x.tally_invoice_made ? <TallyInvoiceChip made={false} /> : null}</span>
                </div>
                <p className="cell-sub">
                  {[`Order ${x.order.label}`, x.company.name, x.planned_date ? `planned ${dmy(x.planned_date)}` : null, x.transporter?.name ?? null, x.vehicle_no ? `vehicle ${x.vehicle_no}` : null].filter(Boolean).join(" · ")}
                </p>
                {x.ship_to ? <p className="pre-wrap picklist-shipto">Ship to: {x.ship_to}</p> : null}
                <div className="table-wrap">
                  <table className="table table-compact picklist-table">
                    <thead><tr><th className="col-tick">Picked</th><th>Product</th><th className="num-col">Quantity</th><th className="col-stock">Free stock</th></tr></thead>
                    <tbody>
                      {x.lines.map((l) => (
                        <tr key={l.sales_line_id}>
                          <td className="col-tick"><span className="tick-box" aria-hidden /></td>
                          <td><span className="cell-main">{l.product.name}</span>{l.product.tally_item && l.product.tally_item !== l.product.name ? <div className="cell-sub">Tally: {l.product.tally_item}</div> : null}</td>
                          <td className="num num-col cell-main">{qty(l.qty, l.unit)}</td>
                          <td className="col-stock"><FreeStock f={l.free_stock} unit={l.unit} /></td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
                {x.notes ? <p className="cell-sub pre-wrap">Notes: {x.notes}</p> : null}
              </section>
            ))}
            <p className="print-only cell-sub">Vahikosha · Your books. Your data. Your control.</p>
          </>
        )}
    </div>
  );
}

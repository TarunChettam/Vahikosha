// The dispatches list: a dense table on a PC, cards on a phone. Tick dispatches to print one
// pick list for them.

import { useState } from "react";
import { Banner, Button, EmptyState, Loading, Select, TextInput } from "../../../ui/kit";
import { SearchBox, useDebounced } from "../../../ui/list";
import { dmy } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { DS_STATUS, DS_STATUSES } from "./logic";
import { DsStatusBadge, LoadError, TallyInvoiceChip } from "./shared";
import type { DispatchList, DispatchRow } from "./types";

const MAX_PICK = 100;

export function Dispatches({ onOpen, onPrint }: { onOpen: (id: string) => void; onPrint: (ids: string[]) => void }) {
  const s = useSession();
  const [status, setStatus] = useState("active");
  const [q, setQ] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [company, setCompany] = useState("");
  const [picked, setPicked] = useState<string[]>([]);
  const dq = useDebounced(q.trim());
  const qs = new URLSearchParams({ status });
  if (dq) qs.set("q", dq);
  if (from) qs.set("from", from);
  if (to) qs.set("to", to);
  if (company) qs.set("workspace_id", company);
  const list = useLoad<DispatchList>(s.ws(`/dispatch?${qs}`));
  const filtered = !!dq || status !== "active" || !!from || !!to || !!company;
  const toggle = (id: string) => setPicked((p) => (p.includes(id) ? p.filter((x) => x !== id) : p.length >= MAX_PICK ? p : [...p, id]));
  const rows = list.data?.dispatches ?? [];
  // Only planned or packed dispatches have something to pick; keep a choice only while it is listed as one.
  const pickable = new Set(rows.filter((d) => canPick(d.status)).map((d) => d.id));
  const chosen = picked.filter((id) => pickable.has(id));
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search number, party, LR or vehicle" />
        <div className="filters">
          <label className="sr-only" htmlFor="ds-status">Status</label>
          <Select id="ds-status" value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="active">Planned, packed or on the way</option>
            {DS_STATUSES.map((st) => <option key={st} value={st}>{DS_STATUS[st][0]}</option>)}
            <option value="all">All</option>
          </Select>
          <label className="inline-field" htmlFor="ds-from"><span>From</span><TextInput id="ds-from" type="date" value={from} max={to || undefined} onChange={(e) => setFrom(e.target.value)} /></label>
          <label className="inline-field" htmlFor="ds-to"><span>To</span><TextInput id="ds-to" type="date" value={to} min={from || undefined} onChange={(e) => setTo(e.target.value)} /></label>
          {s.sameOrg.length > 1 ? (
            <>
              <label className="sr-only" htmlFor="ds-co">Company</label>
              <Select id="ds-co" value={company} onChange={(e) => setCompany(e.target.value)}>
                <option value="">All companies</option>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
        </div>
      </div>
      {chosen.length ? (
        <div className="pick-bar" role="region" aria-label="Chosen dispatches">
          <span className="cell-main">{chosen.length} chosen</span>
          <Button size="sm" variant="ghost" onClick={() => setPicked([])}>Clear</Button>
          <Button size="sm" variant="primary" icon="print" onClick={() => onPrint(chosen)}>Pick list for these</Button>
        </div>
      ) : null}
      {list.error && !list.data ? <LoadError what="dispatches" error={list.error} onRetry={() => void list.reload()} />
        : !list.data ? <Loading label="Loading dispatches" />
        : !rows.length ? (
          <EmptyState icon="dispatch" title={filtered ? "No dispatch matches" : "No dispatch planned or on the way"}>
            {filtered ? null : <p>Plan one from Ready to dispatch, or show All to see delivered and cancelled ones.</p>}
          </EmptyState>
        ) : (
          <>
            {list.error ? <Banner tone="warning" title="Could not refresh">{list.error}</Banner> : list.loading ? <p className="cell-sub" role="status">Refreshing…</p> : null}
            <Rows rows={rows} picked={chosen} onToggle={toggle} onOpen={onOpen} />
            <p className="muted">{rows.length === 500 ? "The newest 500 shown. Filter by date to find older ones." : `${rows.length} shown`}</p>
          </>
        )}
    </div>
  );
}

function canPick(s: DispatchRow["status"]) {
  return s === "planned" || s === "packed";
}

function when(d: DispatchRow) {
  if (d.status === "delivered" && d.delivered_on) return { date: d.delivered_on, sub: "Delivered" };
  if (d.dispatch_date) return { date: d.dispatch_date, sub: "Dispatched" };
  return { date: d.planned_date, sub: "Planned for" };
}

function Rows({ rows, picked, onToggle, onOpen }: { rows: DispatchRow[]; picked: string[]; onToggle: (id: string) => void; onOpen: (id: string) => void }) {
  return (
    <>
      <div className="table-wrap sales-table">
        <table className="table">
          <thead>
            <tr>
              <th className="col-pick"><span className="sr-only">Choose for pick list (planned or packed)</span></th>
              <th>Number</th><th>Date</th><th>Party</th><th>Order</th><th>Transport</th><th className="num-col">Lines</th><th>Status</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((d) => {
              const w = when(d);
              return (
                <tr key={d.id} className="row-link" tabIndex={0} role="link" aria-label={`Open dispatch ${d.label}, ${d.party.name}`}
                  onClick={() => onOpen(d.id)} onKeyDown={(k) => k.target === k.currentTarget && (k.key === "Enter" || k.key === " ") && (k.preventDefault(), onOpen(d.id))}>
                  <td className="col-pick" onClick={(e) => e.stopPropagation()}>
                    {canPick(d.status) ? <label className="check"><input type="checkbox" checked={picked.includes(d.id)} onChange={() => onToggle(d.id)} aria-label={`Choose ${d.label} for the pick list`} /></label> : null}
                  </td>
                  <td><span className="cell-main mono">{d.label}</span>{d.company.name ? <div className="cell-sub">{d.company.name}</div> : null}</td>
                  <td className="num">{dmy(w.date)}<div className="cell-sub">{w.sub}</div></td>
                  <td><div className="cell-main">{d.party.name}</div></td>
                  <td><span className="mono">{d.order.label}</span></td>
                  <td>
                    <div>{d.transporter?.name ?? (d.vehicle_no ? "Own vehicle" : "—")}</div>
                    <div className="cell-sub">{[d.vehicle_no, d.lr_no ? `LR ${d.lr_no}` : null].filter(Boolean).join(" · ")}</div>
                  </td>
                  <td className="num num-col">{d.lines_count}</td>
                  <td><div className="badge-stack"><DsStatusBadge status={d.status} />{!d.tally_invoice_made ? <TallyInvoiceChip made={false} /> : null}</div></td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <ul className="sales-cards">
        {rows.map((d) => {
          const w = when(d);
          return (
            <li key={d.id} className="ds-card-row">
              {canPick(d.status) ? <label className="check ds-card-pick"><input type="checkbox" checked={picked.includes(d.id)} onChange={() => onToggle(d.id)} aria-label={`Choose ${d.label} for the pick list`} /></label> : <span className="ds-card-pick" aria-hidden />}
              <button type="button" className="sales-card" onClick={() => onOpen(d.id)}>
                <span className="sales-card-top"><span className="cell-main mono">{d.label}</span><span className="num">{w.sub} {dmy(w.date)}</span></span>
                <span className="cell-main">{d.party.name}</span>
                <span className="cell-sub">{[d.order.label, d.company.name, d.transporter?.name ?? d.vehicle_no, d.lr_no ? `LR ${d.lr_no}` : null].filter(Boolean).join(" · ")}</span>
                <span className="badge-stack"><DsStatusBadge status={d.status} />{!d.tally_invoice_made ? <TallyInvoiceChip made={false} /> : null}</span>
              </button>
            </li>
          );
        })}
      </ul>
    </>
  );
}

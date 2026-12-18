// Purchases: supplier bills scanned on a phone or added on a PC, read, checked and made ready.
// Nothing here writes to Tally (pushing a ready bill comes in a later update). The server decides
// who sees and does what; the screens follow its answers.

import { useEffect, useState } from "react";
import * as offline from "../../../offline/store";
import { purchasesWaiting } from "../../../offline/purchaseScan";
import { Badge, Banner, Button, EmptyState, Loading, PageHeader, Tabs } from "../../../ui/kit";
import { dmy, rupees } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { listState, TABS } from "./logic";
import { Review } from "./Review";
import { Scan } from "./Scan";
import { PurchaseSettings } from "./Settings";
import type { BillList, BillSummary, Status } from "./types";
import "./purchases.css";

type Tab = Status | "settings";
type View = { page: "list" } | { page: "scan" } | { page: "bill"; id: string };

/** Where the section opens: a tab, a bill ("bill:<id>") or the scanner ("scan"). */
function start(tab: string | null): { tab: Tab; view: View } {
  if (tab?.startsWith("bill:")) return { tab: "to_check", view: { page: "bill", id: tab.slice(5) } };
  if (tab === "scan") return { tab: "to_check", view: { page: "scan" } };
  const t = ([...TABS.map((x) => x.id), "settings"] as string[]).includes(tab ?? "") ? (tab as Tab) : "to_check";
  return { tab: t, view: { page: "list" } };
}

export function Purchases() {
  const s = useSession();
  const [init] = useState(() => start(s.tab));
  const [tab, setTab] = useState<Tab>(init.tab);
  const [view, setView] = useState<View>(init.view);
  const [readingAvailable, setReadingAvailable] = useState<boolean | null>(null);
  const go = (v: View) => (setView(v), window.scrollTo?.(0, 0));

  if (view.page === "scan") return <Scan readingAvailable={readingAvailable} onCancel={() => go({ page: "list" })} onOpen={(id) => go({ page: "bill", id })} />;
  if (view.page === "bill") return <Review key={view.id} id={view.id} onBack={() => go({ page: "list" })} onOpen={(id) => go({ page: "bill", id })} />;

  const owner = s.workspace.role_code === "owner";
  const canCreate = s.can("purchases", "create");
  const tabs: { id: Tab; label: string }[] = [...TABS.map(({ id, label }) => ({ id, label })), ...(owner ? [{ id: "settings" as const, label: "Settings" }] : [])];
  return (
    <div className="page pb-screen pb-list">
      <PageHeader
        title="Purchase bills"
        subtitle="Scan a supplier's bill, check what was read, and mark it ready. Nothing is written to Tally yet."
        actions={canCreate ? <Button variant="primary" icon="camera" onClick={() => go({ page: "scan" })}>Scan bill</Button> : undefined}
      />
      <WaitingOnPhone />
      <Tabs tabs={tabs} value={tab} onChange={setTab} label="Purchase bills" />
      {tab === "settings" ? <PurchaseSettings /> : (
        <BillsTab key={tab} status={tab} onOpen={(id) => go({ page: "bill", id })} onScan={canCreate ? () => go({ page: "scan" }) : undefined} onReading={setReadingAvailable} />
      )}
    </div>
  );
}

/** Bills scanned on this phone with no signal, not yet on the server. */
function WaitingOnPhone() {
  const s = useSession();
  const [n, setN] = useState<{ bills: number; refused: number } | null>(null);
  useEffect(() => {
    let live = true;
    const look = async () => {
      if (!(await offline.unlockedFor(s.me.user.login_id))) return;
      const d = await offline.load();
      const w = purchasesWaiting(d.outbox).filter((x) => x.workspace_id === s.workspaceId);
      if (live) setN({ bills: w.length, refused: w.filter((x) => x.refused).length });
    };
    void look().catch(() => undefined);
    const t = setInterval(() => void look().catch(() => undefined), 15_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [s.me.user.login_id, s.workspaceId]);
  if (!n?.bills) return null;
  return (
    <Banner tone={n.refused ? "danger" : "info"} title={`${n.bills} bill${n.bills === 1 ? "" : "s"} scanned offline, waiting on this phone`}>
      {n.refused ? "Vahikosha did not accept some of it. Open Work offline (when not connected) or the waiting list to fix or remove it." : "They are sent and read as soon as this phone reaches Vahikosha. Nothing is lost if you close the app."}
    </Banner>
  );
}

function BillsTab({ status, onOpen, onScan, onReading }: { status: Status; onOpen: (id: string) => void; onScan?: () => void; onReading: (v: boolean) => void }) {
  const s = useSession();
  const list = useLoad<BillList>(s.ws(`/purchases/bills?status=${status}`));
  const d = list.data;
  useEffect(() => {
    if (d) onReading(d.reading_available);
  }, [d?.reading_available]); // eslint-disable-line react-hooks/exhaustive-deps
  // Bills being read change on their own: look again every few seconds while any is listed.
  const anyReading = !!d?.bills.some((b) => b.status === "reading");
  useEffect(() => {
    if (!anyReading) return;
    const t = setInterval(() => void list.reload(), 5_000);
    return () => clearInterval(t);
  }, [anyReading, list.reload]); // eslint-disable-line react-hooks/exhaustive-deps
  const tab = TABS.find((t) => t.id === status)!;

  if (list.error && !d) {
    return <Banner tone="danger" title="Could not load the bills" action={<Button size="sm" icon="refresh" onClick={() => void list.reload()}>Try again</Button>}>{list.error}</Banner>;
  }
  if (!d) return <Loading label="Loading bills" />;
  return (
    <div className="form">
      {list.error ? (
        <Banner tone="warning" title="Showing the bills as last loaded" action={<Button size="sm" icon="refresh" busy={list.loading} onClick={() => void list.reload()}>Try again</Button>}>{list.error}</Banner>
      ) : null}
      {status === "to_check" && !d.reading_available ? (
        <p className="cell-sub">Bill reading is off, so scanned bills open for typing in. {s.workspace.role_code === "owner" ? "Turn it on under Settings." : "The Owner can turn it on."}</p>
      ) : null}
      {!d.bills.length ? (
        <EmptyState icon="purchase" title={tab.empty}
          action={status === "to_check" && onScan ? <Button variant="primary" icon="camera" onClick={onScan}>Scan bill</Button> : undefined}>
          {status === "to_check" ? <p>Scan a supplier's bill with a phone, or add its PDF or photos on a PC with Scan bill.</p> : null}
        </EmptyState>
      ) : (
        <>
          {list.loading ? <p className="cell-sub" role="status">Refreshing…</p> : null}
          <BillRows bills={d.bills} onOpen={onOpen} />
          <p className="muted">{d.bills.length === 500 ? "The newest 500 shown." : `${d.bills.length} bill${d.bills.length === 1 ? "" : "s"}`}</p>
        </>
      )}
    </div>
  );
}

/** The bill's state badge (Reading, Could not read, Discarded), else the counts of its checks. */
function ListBadges({ b }: { b: BillSummary }) {
  const st = listState(b);
  if (st.badge) return <Badge tone={st.badge[1]}>{st.badge[0]}</Badge>;
  const c = b.checks_summary;
  if (!c.block && !c.warn) return <Badge tone="success">OK</Badge>;
  return (
    <span className="badge-stack">
      {c.block ? <Badge tone="danger">{c.block} to fix</Badge> : null}
      {c.warn ? <Badge tone="warning">{c.warn} to check</Badge> : null}
    </span>
  );
}

const supplierOf = (b: BillSummary) => listState(b).supplier;
const cardMeta = (b: BillSummary) => [b.bill_no ? `Bill ${b.bill_no}` : null, b.bill_date ? dmy(b.bill_date) : null, b.company?.name].filter(Boolean).join(" · ");
const when = (ms: number) => new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(ms);

/** A dense table on a PC, cards on a phone. */
function BillRows({ bills, onOpen }: { bills: BillSummary[]; onOpen: (id: string) => void }) {
  return (
    <>
      <div className="table-wrap sales-table">
        <table className="table table-compact">
          <thead>
            <tr>
              <th>Company</th><th>Supplier</th><th>Bill no.</th><th>Date</th><th className="num-col">Total</th><th className="num-col">Pages</th><th>Checks</th><th>Scanned by</th>
            </tr>
          </thead>
          <tbody>
            {bills.map((b) => (
              <tr key={b.id} className="row-link" tabIndex={0} role="link" aria-label={`Open bill ${b.bill_no ?? ""} from ${supplierOf(b)}`}
                onClick={() => onOpen(b.id)} onKeyDown={(k) => (k.key === "Enter" || k.key === " ") && (k.preventDefault(), onOpen(b.id))}>
                <td>{b.company?.name ?? <span className="muted">Not found yet</span>}</td>
                <td>
                  <div className="cell-main">{supplierOf(b)}</div>
                  {b.supplier_gstin ? <div className="cell-sub mono">{b.supplier_gstin}</div> : null}
                  {listState(b).note ? <div className="cell-sub pb-list-note">{listState(b).note}</div> : null}
                </td>
                <td className="mono">{b.bill_no ?? "—"}</td>
                <td className="num">{dmy(b.bill_date)}</td>
                <td className="num num-col">{b.total != null ? rupees(b.total) : "—"}</td>
                <td className="num num-col">{b.page_count}</td>
                <td><ListBadges b={b} /></td>
                <td><div>{b.created_by.name ?? "—"}</div><div className="cell-sub">{when(b.created_at)}</div></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ul className="sales-cards">
        {bills.map((b) => (
          <li key={b.id}>
            <button type="button" className="sales-card" onClick={() => onOpen(b.id)}>
              <span className="sales-card-top">
                <span className="cell-main">{supplierOf(b)}</span>
                <span className="num cell-main">{b.total != null ? `₹${rupees(b.total)}` : ""}</span>
              </span>
              {cardMeta(b) ? <span className="cell-sub">{cardMeta(b)}</span> : null}
              {listState(b).note ? <span className="cell-sub pb-list-note">{listState(b).note}</span> : null}
              <span className="cell-sub">{b.page_count} page{b.page_count === 1 ? "" : "s"} · {b.created_by.name ?? "—"}, {when(b.created_at)}</span>
              <span className="badge-stack"><ListBadges b={b} /></span>
            </button>
          </li>
        ))}
      </ul>
    </>
  );
}

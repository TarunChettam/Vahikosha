// Sales & Orders: enquiries, quotations, orders and returns, kept in Vahikosha only. Nothing
// here writes to Tally; the accountant makes each company's invoice in Tally as usual and links
// it to the order afterwards.

import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Dialog, EmptyState, Field, Loading, PageHeader, Select, Tabs, TextInput } from "../../../ui/kit";
import { SearchBox, useDebounced } from "../../../ui/list";
import { dmy, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { DocForm } from "./DocForm";
import { DocPage } from "./DocPage";
import { KIND, STATUS, STATUSES_OF, shortBy } from "./logic";
import { DocRows, FreeStock } from "./shared";
import type { DocList, Kind, PendingLine } from "./types";

type Tab = "order" | "quotation" | "enquiry" | "return" | "pending" | "approval";
type View = { page: "list" } | { page: "doc"; id: string } | { page: "form"; kind: Kind; edit?: string; party?: string };

const TAB_KIND: Partial<Record<Tab, Kind>> = { order: "order", quotation: "quotation", enquiry: "enquiry", return: "return" };

/** Where the section opens: a tab, a document ("doc:<id>") or a new form ("new:<kind>[:<party>]"). */
function start(tab: string | null): { tab: Tab; view: View } {
  if (tab?.startsWith("doc:")) return { tab: "order", view: { page: "doc", id: tab.slice(4) } };
  if (tab?.startsWith("new:")) {
    const [, k, party] = tab.split(":");
    const kind = (["order", "quotation", "enquiry", "return"].includes(k ?? "") ? k : "order") as Kind;
    return { tab: kind, view: { page: "form", kind, party } };
  }
  const t = (["order", "quotation", "enquiry", "return", "pending", "approval"].includes(tab ?? "") ? tab : "order") as Tab;
  return { tab: t, view: { page: "list" } };
}

export function Sales() {
  const s = useSession();
  const [init] = useState(() => start(s.tab));
  const [tab, setTab] = useState<Tab>(init.tab);
  const [view, setView] = useState<View>(init.view);
  const go = (v: View) => (setView(v), window.scrollTo?.(0, 0));

  if (view.page === "doc") {
    return <DocPage id={view.id} onBack={() => go({ page: "list" })} onOpen={(id) => go({ page: "doc", id })} onEdit={(d) => go({ page: "form", kind: d.kind, edit: d.id })} />;
  }
  if (view.page === "form") {
    return (
      <DocForm kind={view.kind} editId={view.edit} partyId={view.party}
        onCancel={() => go(view.edit ? { page: "doc", id: view.edit } : { page: "list" })}
        onSaved={(id) => go({ page: "doc", id })} />
    );
  }
  return <SalesList tab={tab} setTab={setTab} onOpen={(id) => go({ page: "doc", id })} onNew={(kind) => go({ page: "form", kind })} />;
}

function SalesList({ tab, setTab, onOpen, onNew }: { tab: Tab; setTab: (t: Tab) => void; onOpen: (id: string) => void; onNew: (k: Kind) => void }) {
  const s = useSession();
  const approval = useLoad<DocList>(s.ws("/sales/docs?kind=order&status=waiting_approval"));
  const waiting = approval.data?.docs.length ?? 0;
  const tabs: { id: Tab; label: string; count?: number }[] = [
    { id: "order", label: "Orders" },
    { id: "quotation", label: "Quotations" },
    { id: "enquiry", label: "Enquiries" },
    { id: "return", label: "Returns" },
    { id: "pending", label: "Pending lines" },
    { id: "approval", label: "Waiting approval", count: waiting },
  ];
  const kind = TAB_KIND[tab] ?? "order";
  const canCreate = s.can("sales", "create");
  return (
    <div className="page">
      <PageHeader
        title="Sales & Orders"
        subtitle="Enquiries, quotations, orders and returns. Orders are never pushed to Tally: invoices are made in Tally and linked here."
        actions={
          <>
            <ApprovalRules />
            {canCreate ? <Button variant="primary" icon={KIND[kind].icon} onClick={() => onNew(kind)}>New {KIND[kind].one.toLowerCase()}</Button> : null}
          </>
        }
      />
      <Tabs tabs={tabs} value={tab} onChange={setTab} label="Sales" />
      {tab === "pending" ? <PendingLines onOpen={onOpen} /> : tab === "approval" ? (
        <Docs key="approval" kind="order" fixedStatus="waiting_approval" onOpen={onOpen} onNew={onNew} showReasons />
      ) : (
        <Docs key={tab} kind={kind} onOpen={onOpen} onNew={onNew} />
      )}
    </div>
  );
}

function Docs({ kind, fixedStatus, onOpen, onNew, showReasons }: { kind: Kind; fixedStatus?: string; onOpen: (id: string) => void; onNew: (k: Kind) => void; showReasons?: boolean }) {
  const s = useSession();
  const [status, setStatus] = useState(fixedStatus ?? "active");
  const [q, setQ] = useState("");
  const [company, setCompany] = useState("");
  const dq = useDebounced(q.trim());
  const qs = new URLSearchParams({ kind, status, q: dq });
  if (company) qs.set("workspace_id", company);
  const list = useLoad<DocList>(s.ws(`/sales/docs?${qs}`));
  const many = s.sameOrg.length > 1;
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search party, number or note" />
        <div className="filters">
          {!fixedStatus ? (
            <>
              <label className="sr-only" htmlFor="sales-status">Status</label>
              <Select id="sales-status" value={status} onChange={(e) => setStatus(e.target.value)}>
                <option value="active">Open and in progress</option>
                {STATUSES_OF[kind].map((st) => <option key={st} value={st}>{STATUS[st][0]}</option>)}
                <option value="all">All</option>
              </Select>
            </>
          ) : null}
          {many ? (
            <>
              <label className="sr-only" htmlFor="sales-co">Company</label>
              <Select id="sales-co" value={company} onChange={(e) => setCompany(e.target.value)}>
                <option value="">All companies</option>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
        </div>
      </div>
      <DocListBody list={list} kind={kind} onOpen={onOpen} onNew={onNew} showReasons={showReasons} filtered={!!dq || status !== (fixedStatus ?? "active") || !!company} waiting={!!fixedStatus} hideReplaced={status === "draft"} />
    </div>
  );
}

function DocListBody({ list, kind, onOpen, onNew, showReasons, filtered, waiting, hideReplaced }: {
  list: ReturnType<typeof useLoad<DocList>>; kind: Kind; onOpen: (id: string) => void; onNew?: (k: Kind) => void; showReasons?: boolean; filtered?: boolean; waiting?: boolean;
  /** The Draft filter: a quotation replaced by a revision is not a draft any more. */
  hideReplaced?: boolean;
}) {
  if (list.error) {
    return (
      <Banner tone="danger" title={`Could not load ${KIND[kind].many.toLowerCase()}`} action={<Button size="sm" icon="refresh" onClick={() => void list.reload()}>Try again</Button>}>
        {list.error}
      </Banner>
    );
  }
  if (!list.data) return <Loading label={`Loading ${KIND[kind].many.toLowerCase()}`} />;
  const d = hideReplaced ? { ...list.data, docs: list.data.docs.filter((x) => !x.replaced_by) } : list.data;
  if (!d.docs.length) {
    return (
      <EmptyState icon={KIND[kind].icon} title={waiting ? "No order is waiting for approval" : filtered ? `No ${KIND[kind].many.toLowerCase()} match` : `No ${KIND[kind].many.toLowerCase()} yet`}
        action={!filtered && !waiting && d.can_create && onNew ? <Button variant="primary" icon={KIND[kind].icon} onClick={() => onNew(kind)}>New {KIND[kind].one.toLowerCase()}</Button> : undefined}>
        {waiting ? <p>Orders over a party's credit limit or with a bill overdue too long wait here for the Owner or an Accountant.</p> : !d.can_create && !filtered ? <p>Your role can see sales documents but not make them.</p> : null}
      </EmptyState>
    );
  }
  return (
    <>
      {list.loading ? <p className="cell-sub" role="status">Refreshing…</p> : null}
      <DocRows docs={d.docs} onOpen={onOpen} showReasons={showReasons} />
      <p className="muted">{d.docs.length === 500 ? "The newest 500 shown. Search or filter to find older ones." : `${d.docs.length} shown`}</p>
    </>
  );
}

/** One party's sales documents, for the party page. */
export function PartyOrders({ partyId }: { partyId: string }) {
  const s = useSession();
  const [kind, setKind] = useState<Kind | "">("");
  const list = useLoad<DocList>(s.ws(`/sales/docs?party_id=${encodeURIComponent(partyId)}&status=all${kind ? `&kind=${kind}` : ""}`));
  return (
    <div className="form">
      <div className="toolbar">
        <div className="filters">
          <label className="sr-only" htmlFor="po-kind">Kind</label>
          <Select id="po-kind" value={kind} onChange={(e) => setKind(e.target.value as Kind | "")}>
            <option value="">All kinds</option>
            {(Object.keys(KIND) as Kind[]).map((k) => <option key={k} value={k}>{KIND[k].many}</option>)}
          </Select>
        </div>
        {s.can("sales", "create") ? (
          <div className="filters">
            <Button variant="primary" icon="sales-order" onClick={() => s.go("sales", `new:order:${partyId}`)}>New order</Button>
            <Button icon="quotation" onClick={() => s.go("sales", `new:quotation:${partyId}`)}>New quotation</Button>
          </div>
        ) : null}
      </div>
      <DocListBody list={list} kind={kind || "order"} onOpen={(id) => s.go("sales", `doc:${id}`)} filtered={!!kind} />
    </div>
  );
}

function PendingLines({ onOpen }: { onOpen: (id: string) => void }) {
  const s = useSession();
  const [company, setCompany] = useState("");
  const [q, setQ] = useState("");
  const [shortOnly, setShortOnly] = useState(false);
  const list = useLoad<{ lines: PendingLine[] }>(s.ws(`/sales/pending${company ? `?workspace_id=${company}` : ""}`));
  const dq = useDebounced(q.trim().toLowerCase());
  const rows = (list.data?.lines ?? []).filter(
    (l) => (!dq || l.party.name.toLowerCase().includes(dq) || l.product.name.toLowerCase().includes(dq) || l.label.toLowerCase().includes(dq)) && (!shortOnly || shortBy(l.remaining_qty, l.free_stock.free_qty) > 0),
  );
  return (
    <div className="form">
      <p className="muted">Lines of confirmed orders not yet fully invoiced in Tally. Free stock is Tally's closing stock less what confirmed orders still have to deliver.</p>
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search party, product or order" />
        <div className="filters">
          <label className="check"><input type="checkbox" checked={shortOnly} onChange={(e) => setShortOnly(e.target.checked)} /> <span>Short of stock only</span></label>
          {s.sameOrg.length > 1 ? (
            <>
              <label className="sr-only" htmlFor="pend-co">Company</label>
              <Select id="pend-co" value={company} onChange={(e) => setCompany(e.target.value)}>
                <option value="">All companies</option>
                {s.sameOrg.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
        </div>
      </div>
      {list.error ? (
        <Banner tone="danger" title="Could not load pending lines" action={<Button size="sm" icon="refresh" onClick={() => void list.reload()}>Try again</Button>}>{list.error}</Banner>
      ) : !list.data ? <Loading label="Loading pending lines" /> : !rows.length ? (
        <EmptyState icon="sales-order" title={list.data.lines.length ? "No line matches" : "Nothing pending"}>
          {list.data.lines.length ? null : <p>Every confirmed order is fully invoiced in Tally, or none is confirmed yet.</p>}
        </EmptyState>
      ) : (
        <>
          <div className="table-wrap sales-table">
            <table className="table table-compact">
              <thead>
                <tr><th>Order</th><th>Party</th><th>Product</th><th className="num-col">Ordered</th><th className="num-col">Invoiced</th><th className="num-col">Remaining</th><th>Free stock</th></tr>
              </thead>
              <tbody>
                {rows.map((l) => (
                  <tr key={l.line_id} className="row-link" tabIndex={0} role="link" aria-label={`Open order ${l.label}: ${l.product.name} for ${l.party.name}`}
                    onClick={() => onOpen(l.doc_id)} onKeyDown={(k) => (k.key === "Enter" || k.key === " ") && (k.preventDefault(), onOpen(l.doc_id))}>
                    <td><span className="cell-main mono">{l.label}</span><div className="cell-sub">{dmy(l.doc_date)}</div></td>
                    <td><div className="cell-main">{l.party.name}</div><div className="cell-sub">{l.company.name}</div></td>
                    <td>{l.product.name}</td>
                    <td className="num num-col">{qty(l.qty, l.unit)}{l.free_qty ? <div className="cell-sub">+{qty(l.free_qty)} free</div> : null}</td>
                    <td className="num num-col">{qty(l.invoiced_qty)}</td>
                    <td className="num num-col cell-main">{qty(l.remaining_qty, l.unit)}</td>
                    <td><FreeStock f={l.free_stock} unit={l.unit} want={l.remaining_qty} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <ul className="sales-cards">
            {rows.map((l) => (
              <li key={l.line_id}>
                <button type="button" className="sales-card" onClick={() => onOpen(l.doc_id)}>
                  <span className="sales-card-top"><span className="cell-main">{l.product.name}</span><span className="num cell-main">{qty(l.remaining_qty, l.unit)} left</span></span>
                  <span className="cell-sub">{l.party.name} · {l.company.name}</span>
                  <span className="cell-sub mono">{l.label} · {dmy(l.doc_date)}</span>
                  <FreeStock f={l.free_stock} unit={l.unit} want={l.remaining_qty} />
                </button>
              </li>
            ))}
          </ul>
          <p className="muted">{rows.length} line{rows.length === 1 ? "" : "s"}</p>
        </>
      )}
    </div>
  );
}

type Settings = { overdue_days: number; can_change: boolean };

/** When an order waits for approval because of an overdue bill: shown to everyone, changed only
 *  by those the server says may (can_change). */
function ApprovalRules() {
  const s = useSession();
  const cfg = useLoad<Settings>(s.ws("/sales/settings"));
  const [open, setOpen] = useState(false);
  const [days, setDays] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open && cfg.data) (setDays(String(cfg.data.overdue_days)), setError(null));
  }, [open, cfg.data]);
  if (!cfg.data?.can_change) return null;
  async function save() {
    const n = Number(days);
    if (!Number.isInteger(n) || n < 1 || n > 3650) return setError("Enter a number of days from 1 to 3650.");
    setBusy(true);
    setError(null);
    try {
      cfg.setData(await bridge.api<Settings>("PUT", s.ws("/sales/settings"), { overdue_days: n }));
      setOpen(false);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <Button icon="approve" onClick={() => setOpen(true)}>Approval rules</Button>
      <Dialog open={open} title="When an order waits for approval" onClose={() => setOpen(false)} size="sm"
        footer={<><Button variant="ghost" onClick={() => setOpen(false)}>Cancel</Button><Button variant="primary" busy={busy} onClick={() => void save()}>Save</Button></>}>
        <div className="form">
          {error ? <Banner tone="danger">{error}</Banner> : null}
          <p>An order waits for the Owner or an Accountant when the party is over its credit limit, or has a bill overdue by more than:</p>
          <Field label="Days overdue" hint="For every company of the organisation.">
            {(p) => <TextInput {...p} inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} onKeyDown={(e) => e.key === "Enter" && void save()} />}
          </Field>
        </div>
      </Dialog>
    </>
  );
}

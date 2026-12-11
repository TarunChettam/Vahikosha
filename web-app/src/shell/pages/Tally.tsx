import { FormEvent, useEffect, useState } from "react";
import { bridge, BridgeError } from "../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, formatDateTime, Icon, Loading, PageHeader, Select, Tabs, TextInput, CopyButton } from "../../ui/kit";
import { Attachments } from "./attachments/Attachments";
import { IconName } from "../../ui/icons";
import { dmy, drCr, percent, qty, rupees } from "../../ui/money";
import { useSession } from "../session";
import { useLoad } from "../useLoad";

// Read-only views of the business's Tally company, plus the connection settings.
// Nothing on this page writes to Tally.

export type Freshness = { state: "live" | "cached" | "stale" | "never"; last_success_at: number | null; stale_after_s: number; interval_s: number };
type Link = {
  company_name: string | null; company_guid: string | null; product: string | null;
  enabled: boolean; interval_s: number; stale_after_s: number; full_check_hour: number;
  last_attempt_at: number | null; last_success_at: number | null; last_full_at: number | null; last_error: string | null; last_error_code: string | null;
  year_switched_from?: string | null; year_switched_at?: number | null;
};
type Run = { id: string; kind: string; trigger: string; started_at: number; finished_at: number | null; status: "running" | "ok" | "failed"; counts: Record<string, number | string>; error_code: string | null; error: string | null };
type OpenCompany = { name: string; guid: string; books_from: string | null; last_voucher_date: string | null };
type Connector = {
  id: string; pc_name: string; os: string | null; version: string | null; linked_at: number; linked_by: string | null;
  last_seen_at: number | null; online: boolean;
  /** The PC was linked from this business; it feeds these businesses. */
  home?: boolean; businesses?: string[];
  tally: { reachable: boolean; product: string | null; companies: OpenCompany[]; error_code: string | null; error: string | null } | null;
};
export type Status = { link: Link | null; freshness: Freshness; running: boolean; last_run: Run | null; connector: Connector | null };

const PRODUCT: Record<string, string> = { tally_prime: "TallyPrime", tally_erp9: "Tally.ERP 9", unknown: "Tally" };
const ERRORS: Record<string, string> = {
  tally_not_running: "Tally is not open on the Tally PC, or its connection port is off. In Tally, turn on the connection (port 9000) and keep the company open.",
  tally_wrong_company: "The company open in Tally is not the one chosen for this business. Open the right company in Tally.",
  connector_unlinked: "The Tally PC was unlinked while it was syncing.",
  tally_company_not_loaded: "The company is not open in Tally. Open it in Tally and sync again.",
  tally_company_changed: "The company open in Tally has the same name but is a different company. Vahikosha will not mix the two.",
  tally_timeout: "Tally took too long to answer. It may be busy; the next sync will try again.",
  tally_bad_reply: "Something answered on that port, but it is not Tally, or Tally's reply could not be read.",
};

const TALLY_CHANGED = "vk-tally-changed";

export function FreshnessBadge({ f }: { f: Freshness }) {
  const when = f.last_success_at ? formatDateTime(f.last_success_at) : "";
  if (f.state === "live") return <Badge tone="success"><Icon name="sync-ok" size={16} /> Live</Badge>;
  if (f.state === "cached") return <Badge tone="info"><Icon name="sync-pending" size={16} /> Cached · {when}</Badge>;
  if (f.state === "stale") return <Badge tone="warning"><Icon name="stale-data" size={16} /> Stale · {when}</Badge>;
  return <Badge><Icon name="offline" size={16} /> Not synced yet</Badge>;
}

type Tab = "overview" | "ledgers" | "stock" | "vouchers" | "outstanding" | "runs" | "settings";

export function Tally() {
  const s = useSession();
  const status = useLoad<Status>(s.ws("/tally"));
  const canManage = s.can("tally", "manage");
  const canSync = canManage || s.can("tally", "approve");
  const configured = !!status.data?.link?.company_name;
  const [tab, setTab] = useState<Tab>("overview");
  const [msg, setMsg] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const running = status.data?.running ?? false;
  const { reload } = status;
  const stamp = `${running}|${status.data?.freshness.last_success_at}|${status.data?.link?.company_guid}|${status.data?.last_run?.status}`;
  useEffect(() => {
    window.dispatchEvent(new Event(TALLY_CHANGED));
  }, [stamp]);

  // While a sync runs, check every 2 seconds; otherwise every 30.
  useEffect(() => {
    const t = setInterval(() => void reload(), running ? 2000 : 30000);
    return () => clearInterval(t);
  }, [running, reload]);

  // The "started" note goes away once the sync it announced has finished.
  useEffect(() => {
    if (!running && msg?.tone === "success") {
      const t = setTimeout(() => setMsg(null), 4000);
      return () => clearTimeout(t);
    }
  }, [running, msg]);

  async function syncNow(full = false) {
    setMsg(null);
    try {
      const r = await bridge.api<{ connector_online: boolean }>("POST", s.ws("/tally/sync"), { full });
      setMsg(
        r.connector_online
          ? { tone: "success", text: full ? "Full check asked for. It reads everything again and marks what Tally no longer has." : "Sync asked for. The Tally PC starts it within a few seconds." }
          : { tone: "danger", text: "Sync asked for, but the Tally PC is not online. It will sync as soon as the connector checks in." },
      );
      await reload();
    } catch (e) {
      setMsg({ tone: "danger", text: (e as Error).message });
    }
  }

  const tabs: { id: Tab; label: string; icon: IconName }[] = [
    { id: "overview", label: "Overview", icon: "tally" },
    ...(configured
      ? ([
          { id: "ledgers", label: "Ledgers", icon: "party-ledger" },
          { id: "stock", label: "Stock items", icon: "inventory" },
          { id: "vouchers", label: "Vouchers", icon: "sales-invoice" },
          { id: "outstanding", label: "Outstanding", icon: "receivables" },
          { id: "runs", label: "Sync history", icon: "sync-ok" },
        ] as const)
      : []),
    ...(canManage ? [{ id: "settings" as const, label: "Tally PC and company", icon: "server" as IconName }] : []),
  ];

  return (
    <div className="page">
      <PageHeader
        title="Tally Integration"
        subtitle="A copy of your Tally company, kept up to date by the Vahikosha connector on your Tally PC. Vahikosha never writes to Tally on its own."
        actions={
          configured && canSync ? (
            <Button variant="primary" icon="refresh" busy={running} onClick={() => syncNow(false)}>
              {running ? "Syncing" : "Sync now"}
            </Button>
          ) : undefined
        }
      />
      {msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}
      {status.error ? <Banner tone="danger">{status.error}</Banner> : null}
      {!status.data ? (
        <Loading />
      ) : (
        <div>
          <Tabs label="Tally" tabs={tabs} value={tab} onChange={setTab} />
          <div role="tabpanel">
            {tab === "overview" ? <Overview st={status.data} canManage={canManage} canSync={canSync} onSetup={() => setTab("settings")} onFull={() => syncNow(true)} /> : null}
            {tab === "ledgers" ? <Ledgers /> : null}
            {tab === "stock" ? <StockItems /> : null}
            {tab === "vouchers" ? <Vouchers /> : null}
            {tab === "outstanding" ? <Outstanding /> : null}
            {tab === "runs" ? <Runs running={running} /> : null}
            {tab === "settings" ? <Settings st={status.data} onChanged={reload} onSaved={async () => { await reload(); setTab("overview"); }} /> : null}
          </div>
        </div>
      )}
    </div>
  );
}

function Overview({ st, canManage, canSync, onSetup, onFull }: { st: Status; canManage: boolean; canSync: boolean; onSetup: () => void; onFull: () => void }) {
  const s = useSession();
  const configured = !!st.link?.company_name;
  const sum = useLoad<Record<string, number> & { freshness: Freshness }>(configured ? s.ws("/tally/summary") : null);
  const reloadSum = sum.reload;
  useEffect(() => {
    void reloadSum();
  }, [st.running, st.freshness.last_success_at, reloadSum]);
  if (!configured || !st.link) {
    return (
      <Card>
        <EmptyState icon="tally" title="Tally is not connected yet" action={canManage ? <Button variant="primary" icon="server" onClick={onSetup}>Connect Tally</Button> : undefined}>
          <p>{canManage ? "Install the Vahikosha connector on the PC where Tally runs, link it with a one-time code, then choose the company for this business." : "Ask your Owner or Administrator to connect Tally."}</p>
        </EmptyState>
      </Card>
    );
  }
  const l = st.link;
  const err = l.last_error_code ? ERRORS[l.last_error_code] ?? l.last_error : null;
  const c = st.connector;
  const open = c?.tally?.companies ?? [];
  const notOpen = c?.online && c.tally?.reachable && !open.some((x) => (l.company_guid ? x.guid === l.company_guid : x.name === l.company_name));
  return (
    <div className="form">
      {!c ? (
        <Banner tone="warning" title="No Tally PC is linked">The copy below stays as it is, but it will not update until a Tally PC is linked again.{canManage ? <> <Button size="sm" onClick={onSetup}>Link a Tally PC</Button></> : null}</Banner>
      ) : !c.online ? (
        <Banner tone="warning" title="The Tally PC is offline">{c.pc_name} last checked in {formatDateTime(c.last_seen_at)}. Switch it on and make sure the internet is working. The copy below is kept as it was.</Banner>
      ) : c.tally && !c.tally.reachable ? (
        <Banner tone="warning" title="Tally is not open on the Tally PC">{ERRORS[c.tally.error_code ?? ""] ?? c.tally.error ?? "Open Tally and turn on its connection on port 9000."}</Banner>
      ) : notOpen ? (
        <Banner tone="warning" title={`${l.company_name} is not open in Tally`}>Open it in Tally on {c.pc_name} to keep the copy up to date.</Banner>
      ) : null}
      {l.year_switched_from && l.year_switched_at && Date.now() - l.year_switched_at < 30 * 86400000 ? (
        <Banner tone="info" title="New financial year">Syncing {l.company_name} instead of {l.year_switched_from} since {formatDateTime(l.year_switched_at)}. The copy is read again from the new company; everything stays in Tally.</Banner>
      ) : null}
      {err && st.last_run?.status === "failed" ? <Banner tone="warning" title="The last sync did not finish">{err}</Banner> : null}
      {st.freshness.state === "stale" ? (
        <Banner tone="warning" title="Tally data is stale">The last good sync was {formatDateTime(st.freshness.last_success_at)}. Do not rely on balances for money decisions until it syncs again.</Banner>
      ) : null}
      <div className="grid-cards">
        <Card title="Connection">
          <dl className="kv">
            <dt>Company</dt><dd className="cell-main">{l.company_name}</dd>
            <dt>Tally</dt><dd>{PRODUCT[l.product ?? c?.tally?.product ?? ""] ?? "Not checked yet"}{c ? <> on {c.pc_name} · {c.online ? <Badge tone="success">Online</Badge> : <Badge tone="warning">Offline</Badge>}</> : null}</dd>
            <dt>Data</dt><dd><FreshnessBadge f={st.freshness} /></dd>
            <dt>Sync</dt><dd>{l.enabled ? `Every ${Math.round(l.interval_s / 60)} minutes` : "Paused"}</dd>
            <dt>Full check</dt><dd>Nightly at {String(l.full_check_hour).padStart(2, "0")}:00 · last {formatDateTime(l.last_full_at)}</dd>
          </dl>
          {canSync ? <div style={{ marginTop: 16 }}><Button size="sm" icon="refresh" onClick={onFull} disabled={st.running}>Run the full check now</Button></div> : null}
        </Card>
        <Card title="In Vahikosha’s copy">
          {!sum.data ? <Loading /> : (
            <dl className="kv">
              <dt>Ledgers</dt><dd className="num">{sum.data.ledgers}</dd>
              <dt>Stock items</dt><dd className="num">{sum.data.stock_items}</dd>
              <dt>Vouchers</dt><dd className="num">{sum.data.vouchers}</dd>
              <dt>Sundry debtors</dt><dd className="num">{drCr(sum.data.debtors_closing_paise ?? 0)}</dd>
              <dt>Sundry creditors</dt><dd className="num">{drCr(sum.data.creditors_closing_paise ?? 0)}</dd>
              <dt>Closing stock</dt><dd className="num">{rupees(Math.abs(sum.data.stock_value_paise ?? 0))}</dd>
            </dl>
          )}
        </Card>
      </div>
      <p className="muted">Check these against Tally's Trial Balance and Stock Summary for the same date. They should match to the rupee.</p>
    </div>
  );
}

function useDebounced(v: string, ms = 250) {
  const [d, setD] = useState(v);
  useEffect(() => {
    const t = setTimeout(() => setD(v), ms);
    return () => clearTimeout(t);
  }, [v, ms]);
  return d;
}

function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return (
    <div className="search">
      <Icon name="search" size={16} />
      <label className="sr-only" htmlFor="tally-search">{placeholder}</label>
      <input id="tally-search" className="input" value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

function Pager({ offset, limit, total, onChange }: { offset: number; limit: number; total: number; onChange: (o: number) => void }) {
  if (total <= limit) return <p className="muted">{total} shown</p>;
  return (
    <div className="toolbar">
      <p className="muted">{offset + 1} to {Math.min(offset + limit, total)} of {total}</p>
      <div style={{ display: "flex", gap: 8 }}>
        <Button size="sm" icon="back" disabled={offset === 0} onClick={() => onChange(Math.max(0, offset - limit))}>Previous</Button>
        <Button size="sm" icon="forward" disabled={offset + limit >= total} onClick={() => onChange(offset + limit)}>Next</Button>
      </div>
    </div>
  );
}

const LIMIT = 100;

type LedgerRow = { guid: string; name: string; parent: string | null; gstin: string | null; state: string | null; mobile: string | null; phone: string | null; closing_paise: number };

function Ledgers() {
  const s = useSession();
  const [q, setQ] = useState("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq]);
  const list = useLoad<{ ledgers: LedgerRow[]; total: number; freshness: Freshness }>(s.ws(`/tally/ledgers?q=${encodeURIComponent(dq)}&limit=${LIMIT}&offset=${offset}`));
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search ledger name or GSTIN" />
        {list.data ? <FreshnessBadge f={list.data.freshness} /> : null}
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.ledgers.length === 0 ? (
        <EmptyState icon="party-ledger" title={dq ? "No ledger matches" : "No ledgers yet"} />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Ledger</th><th>Group</th><th>GSTIN</th><th>Phone</th><th className="num-col">Closing balance</th></tr></thead>
              <tbody>
                {list.data.ledgers.map((l) => (
                  <tr key={l.guid}>
                    <td><div className="cell-main">{l.name}</div>{l.state ? <div className="cell-sub">{l.state}</div> : null}</td>
                    <td>{l.parent ?? "—"}</td>
                    <td className="mono">{l.gstin ?? "—"}</td>
                    <td>{l.mobile ?? l.phone ?? "—"}</td>
                    <td className="num num-col">{drCr(l.closing_paise)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={list.data.total} onChange={setOffset} />
        </>
      )}
    </div>
  );
}

type ItemRow = { guid: string; name: string; parent: string | null; unit: string | null; hsn: string | null; gst_rate_bp: number | null; closing_qty: number; closing_paise: number };

function StockItems() {
  const s = useSession();
  const [q, setQ] = useState("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq]);
  const list = useLoad<{ stock_items: ItemRow[]; total: number; freshness: Freshness }>(s.ws(`/tally/stock-items?q=${encodeURIComponent(dq)}&limit=${LIMIT}&offset=${offset}`));
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search item name or HSN" />
        {list.data ? <FreshnessBadge f={list.data.freshness} /> : null}
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.stock_items.length === 0 ? (
        <EmptyState icon="inventory" title={dq ? "No item matches" : "No stock items yet"} />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Item</th><th>Group</th><th>HSN</th><th className="num-col">GST</th><th className="num-col">Closing stock</th><th className="num-col">Value</th></tr></thead>
              <tbody>
                {list.data.stock_items.map((i) => (
                  <tr key={i.guid}>
                    <td className="cell-main">{i.name}</td>
                    <td>{i.parent ?? "—"}</td>
                    <td className="mono">{i.hsn ?? "—"}</td>
                    <td className="num num-col">{percent(i.gst_rate_bp)}</td>
                    <td className="num num-col">{qty(i.closing_qty, i.unit)}</td>
                    <td className="num num-col">{rupees(Math.abs(i.closing_paise))}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={list.data.total} onChange={setOffset} />
        </>
      )}
    </div>
  );
}

type VoucherRow = { guid: string; date: string; voucher_type: string; number: string | null; party: string | null; amount_paise: number; is_cancelled: boolean; is_optional: boolean };
type VoucherDetail = VoucherRow & {
  narration: string | null; reference: string | null; deleted_in_tally: boolean;
  /** Phase 5d: files kept in Vahikosha for this voucher (by its GUID); null without attachments.view. */
  attachments_count?: number | null;
  ledger_lines: { ledger: string; amount_paise: number }[];
  item_lines: { item: string; qty: number; unit: string | null; rate_paise: number | null; amount_paise: number; discount_bp: number | null; godown: string | null }[];
};

function Vouchers() {
  const s = useSession();
  const [q, setQ] = useState("");
  const [type, setType] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [offset, setOffset] = useState(0);
  const [open, setOpen] = useState<string | null>(null);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, type, from, to]);
  const params = new URLSearchParams({ q: dq, limit: String(LIMIT), offset: String(offset) });
  if (type) params.set("type", type);
  if (from) params.set("from", from);
  if (to) params.set("to", to);
  const list = useLoad<{ vouchers: VoucherRow[]; total: number; voucher_types: string[]; freshness: Freshness }>(s.ws(`/tally/vouchers?${params}`));
  const detail = useLoad<VoucherDetail>(open ? s.ws(`/tally/vouchers/${encodeURIComponent(open)}`) : null);
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search number, party or narration" />
        <label className="sr-only" htmlFor="v-type">Voucher type</label>
        <Select id="v-type" value={type} onChange={(e) => setType(e.target.value)}>
          <option value="">All types</option>
          {list.data?.voucher_types.map((t) => <option key={t} value={t}>{t}</option>)}
        </Select>
        <label className="sr-only" htmlFor="v-from">From date</label>
        <input id="v-from" type="date" className="input" value={from} onChange={(e) => setFrom(e.target.value)} style={{ width: 160 }} />
        <label className="sr-only" htmlFor="v-to">To date</label>
        <input id="v-to" type="date" className="input" value={to} onChange={(e) => setTo(e.target.value)} style={{ width: 160 }} />
        {list.data ? <FreshnessBadge f={list.data.freshness} /> : null}
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.vouchers.length === 0 ? (
        <EmptyState icon="sales-invoice" title="No vouchers match" />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Date</th><th>Type</th><th>Number</th><th>Party</th><th className="num-col">Amount</th></tr></thead>
              <tbody>
                {list.data.vouchers.map((v) => (
                  <tr key={v.guid} className="row-link" tabIndex={0} onClick={() => setOpen(v.guid)} onKeyDown={(e) => e.key === "Enter" && setOpen(v.guid)}>
                    <td className="num">{dmy(v.date)}</td>
                    <td>{v.voucher_type} {v.is_cancelled ? <Badge tone="danger">Cancelled</Badge> : v.is_optional ? <Badge>Optional</Badge> : null}</td>
                    <td className="mono">{v.number ?? "—"}</td>
                    <td>{v.party ?? "—"}</td>
                    <td className="num num-col">{rupees(v.amount_paise)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={list.data.total} onChange={setOffset} />
        </>
      )}
      <Dialog open={!!open} size="lg" title={detail.data ? `${detail.data.voucher_type} ${detail.data.number ?? ""}` : "Voucher"} onClose={() => setOpen(null)} footer={<Button onClick={() => setOpen(null)}>Close</Button>}>
        {!detail.data ? <Loading /> : (
          <div className="form">
            {detail.data.deleted_in_tally ? <Banner tone="warning">This voucher was deleted in Tally. Vahikosha keeps it for history.</Banner> : null}
            <dl className="kv">
              <dt>Date</dt><dd>{dmy(detail.data.date)}</dd>
              <dt>Party</dt><dd>{detail.data.party ?? "—"}</dd>
              {detail.data.reference ? <><dt>Reference</dt><dd>{detail.data.reference}</dd></> : null}
              {detail.data.narration ? <><dt>Narration</dt><dd>{detail.data.narration}</dd></> : null}
            </dl>
            {detail.data.attachments_count !== null ? (
              <div className="stack-sm">
                <Attachments kind="tally_voucher" targetId={detail.data.guid} title="Files in Vahikosha"
                  emptyText="No files yet. Add a photo or PDF of the bill copy." />
                <p className="cell-sub">Kept in Vahikosha with this voucher. Nothing is written into Tally.</p>
              </div>
            ) : null}
            {detail.data.item_lines.length ? (
              <div className="table-wrap">
                <table className="table">
                  <thead><tr><th>Item</th><th className="num-col">Quantity</th><th className="num-col">Rate</th><th className="num-col">Discount</th><th className="num-col">Amount</th></tr></thead>
                  <tbody>
                    {detail.data.item_lines.map((i, n) => (
                      <tr key={n}><td className="cell-main">{i.item}</td><td className="num num-col">{qty(i.qty, i.unit)}</td><td className="num num-col">{i.rate_paise != null ? rupees(i.rate_paise) : "—"}</td><td className="num num-col">{percent(i.discount_bp)}</td><td className="num num-col">{rupees(i.amount_paise)}</td></tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : null}
            <div className="table-wrap">
              <table className="table">
                <thead><tr><th>Ledger</th><th className="num-col">Debit</th><th className="num-col">Credit</th></tr></thead>
                <tbody>
                  {detail.data.ledger_lines.map((l, n) => (
                    <tr key={n}><td>{l.ledger}</td><td className="num num-col">{l.amount_paise < 0 ? rupees(-l.amount_paise) : ""}</td><td className="num num-col">{l.amount_paise > 0 ? rupees(l.amount_paise) : ""}</td></tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}

type Bill = { ledger: string; bill: string; pending_paise: number; bill_date: string | null; due_date: string | null; group: string | null };

function Outstanding() {
  const s = useSession();
  const [side, setSide] = useState<"receivable" | "payable">("receivable");
  const list = useLoad<{ bills: Bill[]; total: number; receivable_paise: number; payable_paise: number; freshness: Freshness }>(
    s.ws(`/tally/outstanding?side=${side}&limit=1000`),
  );
  const today = new Date().toISOString().slice(0, 10);
  const rows = list.data?.bills ?? [];
  const overdue = (b: Bill) => (b.due_date && b.due_date < today ? Math.round((Date.parse(today) - Date.parse(b.due_date)) / 86400000) : 0);
  return (
    <div className="form">
      <div className="toolbar">
        <div style={{ display: "flex", gap: 8 }}>
          <Button size="sm" variant={side === "receivable" ? "primary" : "secondary"} onClick={() => setSide("receivable")}>To receive {list.data ? `· ${rupees(list.data.receivable_paise)}` : ""}</Button>
          <Button size="sm" variant={side === "payable" ? "primary" : "secondary"} onClick={() => setSide("payable")}>To pay {list.data ? `· ${rupees(list.data.payable_paise)}` : ""}</Button>
        </div>
        {list.data ? <FreshnessBadge f={list.data.freshness} /> : null}
      </div>
      <p className="muted">
        Worked out bill by bill from your Tally vouchers and opening balances. Cancelled and optional vouchers do not count.
        {list.data && list.data.total > rows.length ? ` Showing the oldest ${rows.length.toLocaleString("en-IN")} of ${list.data.total.toLocaleString("en-IN")} bills; the totals above cover all of them.` : ""}
      </p>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : rows.length === 0 ? (
        <EmptyState icon="receivables" title="Nothing pending" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead><tr><th>Party</th><th>Bill</th><th>Bill date</th><th>Due</th><th className="num-col">Pending</th></tr></thead>
            <tbody>
              {rows.map((b) => (
                <tr key={`${b.ledger}|${b.bill}`}>
                  <td><div className="cell-main">{b.ledger}</div>{b.group ? <div className="cell-sub">{b.group}</div> : null}</td>
                  <td className="mono">{b.bill || "On account"}</td>
                  <td className="num">{dmy(b.bill_date)}</td>
                  <td className="num">{dmy(b.due_date)} {overdue(b) ? <Badge tone="danger">{overdue(b)} days overdue</Badge> : null}</td>
                  <td className="num num-col">{rupees(Math.abs(b.pending_paise))}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

const KIND: Record<string, string> = { first: "First sync", quick: "Quick sync", full: "Full check" };

function countsText(c: Record<string, number | string>) {
  const parts: string[] = [];
  if (typeof c.ledgers === "number") parts.push(`${c.ledgers} ledgers`);
  if (typeof c.stock_items === "number") parts.push(`${c.stock_items} items`);
  if (typeof c.vouchers === "number") parts.push(`${c.vouchers} vouchers`);
  if (typeof c.marked_deleted === "number" && c.marked_deleted > 0) parts.push(`${c.marked_deleted} marked deleted`);
  return parts.length ? parts.join(", ") : "No changes in Tally";
}

function Runs({ running }: { running: boolean }) {
  const s = useSession();
  const list = useLoad<{ runs: Run[] }>(s.ws("/tally/runs?limit=50"));
  const { reload } = list;
  useEffect(() => {
    void reload();
  }, [running, reload]);
  if (list.error) return <Banner tone="danger">{list.error}</Banner>;
  if (!list.data) return <Loading />;
  if (list.data.runs.length === 0) return <EmptyState icon="sync-ok" title="No syncs yet" />;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead><tr><th>Started</th><th>Kind</th><th>Result</th><th>Read from Tally</th><th className="num-col">Took</th></tr></thead>
        <tbody>
          {list.data.runs.map((r) => (
            <tr key={r.id}>
              <td>{formatDateTime(r.started_at)}<div className="cell-sub">{r.trigger === "manual" ? "Started by hand" : "On schedule"}</div></td>
              <td>{KIND[r.kind] ?? r.kind}</td>
              <td>
                {r.status === "ok" ? <Badge tone="success"><Icon name="status-success" size={16} /> Done</Badge> : r.status === "running" ? <Badge tone="info"><Icon name="sync-pending" size={16} /> Running</Badge> : <Badge tone="danger"><Icon name="status-danger" size={16} /> Failed</Badge>}
                {r.error ? <div className="cell-sub">{ERRORS[r.error_code ?? ""] ?? r.error}</div> : null}
              </td>
              <td>{countsText(r.counts)}</td>
              <td className="num num-col">{r.finished_at ? `${Math.max(1, Math.round((r.finished_at - r.started_at) / 1000))} s` : "—"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

type Download = { version: string; url: string; sha256: string } | null;

/** The Tally PC: the connector program that reads Tally there and sends the data here. */
function TallyPc({ st, onChanged }: { st: Status; onChanged: () => void }) {
  const s = useSession();
  const c = st.connector;
  const dl = useLoad<{ download: Download }>(c ? null : s.ws("/tally/connector/download"));
  const [code, setCode] = useState<{ code: string; expires_at: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmUnlink, setConfirmUnlink] = useState(false);

  // While a code is showing, look for the connector every 3 seconds.
  useEffect(() => {
    if (!code || c) return;
    const t = setInterval(onChanged, 3000);
    return () => clearInterval(t);
  }, [code, c, onChanged]);
  useEffect(() => {
    if (c) setCode(null);
  }, [c]);

  async function makeCode() {
    setBusy(true);
    setError(null);
    try {
      setCode(await bridge.api<{ code: string; expires_at: number }>("POST", s.ws("/tally/connector/code")));
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function unlink() {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("DELETE", s.ws("/tally/connector"));
      setConfirmUnlink(false);
      onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  if (c) {
    const t = c.tally;
    return (
      <Card title="Tally PC">
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <dl className="kv">
          <dt>PC</dt><dd className="cell-main">{c.pc_name}</dd>
          <dt>Connector</dt><dd>{c.online ? <Badge tone="success"><Icon name="sync-ok" size={16} /> Online</Badge> : <Badge tone="warning"><Icon name="offline" size={16} /> Offline since {formatDateTime(c.last_seen_at)}</Badge>}</dd>
          <dt>Tally</dt>
          <dd>
            {!t ? "Not checked yet" : t.reachable ? `${PRODUCT[t.product ?? ""] ?? "Tally"} is open · ${t.companies.length} ${t.companies.length === 1 ? "company" : "companies"} open` : ERRORS[t.error_code ?? ""] ?? t.error ?? "Tally is not answering"}
          </dd>
          <dt>Version</dt><dd className="mono">{c.version ?? "—"}</dd>
          <dt>Linked</dt><dd>{formatDateTime(c.linked_at)}{c.linked_by ? ` by ${c.linked_by}` : ""}</dd>
          {c.businesses && c.businesses.length > 1 ? <><dt>Syncs</dt><dd>{c.businesses.join(", ")}</dd></> : null}
        </dl>
        <div className="toolbar" style={{ marginTop: 16 }}>
          <Button variant="danger" size="sm" onClick={() => setConfirmUnlink(true)}>{c.home === false ? "Stop syncing this business" : "Unlink this PC"}</Button>
        </div>
        <Dialog open={confirmUnlink} size="sm" title={c.home === false ? "Stop syncing this business?" : "Unlink the Tally PC?"} onClose={() => setConfirmUnlink(false)} footer={<><Button onClick={() => setConfirmUnlink(false)}>Cancel</Button><Button variant="danger" busy={busy} onClick={unlink}>{c.home === false ? "Stop syncing" : "Unlink"}</Button></>}>
          {c.home === false ? (
            <p>{c.pc_name} stops reading Tally for this business only; your other businesses keep syncing. The copy already in Vahikosha is kept. Tick the company again on the Tally page to start again.</p>
          ) : (
            <p>{c.pc_name} stops sending Tally data at once{c.businesses && c.businesses.length > 1 ? ` for every business it syncs (${c.businesses.join(", ")})` : ""}. The copy already in Vahikosha is kept. To link a PC again you need a new code.</p>
          )}
        </Dialog>
      </Card>
    );
  }

  const d = dl.data?.download;
  return (
    <Card title="Link the Tally PC">
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <Banner tone="info" title="Already linked from another business?">One Tally PC syncs all your companies. Open that business, go to Tally › Tally PC and company, and tick this company there. No new code is needed.</Banner>
      <ol className="howto">
        <li>
          <strong>On the PC where Tally runs, install the Vahikosha connector.</strong>
          <div className="cell-sub">
            {d ? <><a href={d.url} rel="noopener">Download the connector</a> (version {d.version}). It runs in the background and updates itself.</> : dl.data ? "The connector download is not published yet. Ask your Vahikosha support contact for it." : "Checking for the download…"}
          </div>
        </li>
        <li>
          <strong>In Tally, turn on its connection.</strong>
          <div className="cell-sub">TallyPrime: Help › Settings › Connectivity, set “TallyPrime acts as” to Both or Server, port 9000. Tally.ERP 9: F12 › Advanced Configuration.</div>
        </li>
        <li>
          <strong>Link it with a one-time code.</strong>
          <div className="cell-sub">The connector opens a page in the browser on that PC. Type this code there.</div>
          <div style={{ marginTop: 8 }}>
            {code ? (
              <div className="link-code">
                <span className="mono code-big">{code.code}</span>
                <CopyButton text={code.code} label="Copy code" />
                <span className="cell-sub">Works once, until {formatDateTime(code.expires_at)}. Waiting for the Tally PC…</span>
              </div>
            ) : (
              <Button variant="primary" icon="computer" busy={busy} onClick={makeCode}>Make a link code</Button>
            )}
          </div>
        </li>
      </ol>
    </Card>
  );
}

function Settings({ st, onSaved, onChanged }: { st: Status; onSaved: () => void; onChanged: () => void }) {
  const s = useSession();
  const l = st.link;
  const open = st.connector?.tally?.companies ?? [];
  const [f, setF] = useState({
    company: l?.company_name ?? "",
    guid: l?.company_guid ?? "",
    interval: String(l?.interval_s ?? 300),
    stale: String(l?.stale_after_s ?? 86400),
    hour: String(l?.full_check_hour ?? 2),
    enabled: l?.enabled ?? true,
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmReplace, setConfirmReplace] = useState(false);

  // Offer the first open company when none is chosen yet.
  useEffect(() => {
    if (!f.company && open[0]) setF((x) => ({ ...x, company: open[0]!.name, guid: open[0]!.guid }));
  }, [open, f.company]);

  async function save(e: FormEvent | null, replace = false) {
    e?.preventDefault();
    if (!f.company) {
      setError("Open your company in Tally on the Tally PC, then choose it here.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await bridge.api("PUT", s.ws("/tally/settings"), {
        company_name: f.company, company_guid: f.guid || null,
        enabled: f.enabled, interval_s: Number(f.interval), stale_after_s: Number(f.stale), full_check_hour: Number(f.hour),
        replace_company: replace,
      });
      setConfirmReplace(false);
      onSaved();
    } catch (err) {
      const be = err as BridgeError;
      if (be.code === "conflict" && be.message.includes("another Tally company")) setConfirmReplace(true);
      else setError(be.message);
    } finally {
      setBusy(false);
    }
  }

  const chosenOpen = open.some((c) => (f.guid ? c.guid === f.guid : c.name === f.company));
  return (
    <div className="form" style={{ maxWidth: 720 }}>
      <TallyPc st={st} onChanged={onChanged} />
      {st.connector ? <SyncCompanies onChanged={onChanged} /> : null}
      {st.connector ? (
        <Card title="Company for this business">
          <form className="form" onSubmit={save} noValidate>
            {error ? <Banner tone="danger">{error}</Banner> : null}
            {!open.length ? (
              <Banner tone="info" title="No company is open in Tally">Open the company in Tally on {st.connector.pc_name}. This list refreshes on its own.</Banner>
            ) : null}
            <Field label="Tally company" hint="Companies open in Tally on the Tally PC right now. Each business syncs one company.">
              {(p) => (
                <Select {...p} value={f.guid || f.company} onChange={(e) => {
                  const c = open.find((x) => x.guid === e.target.value || x.name === e.target.value);
                  setF({ ...f, company: c?.name ?? f.company, guid: c?.guid ?? "" });
                }}>
                  {f.company && !chosenOpen ? <option value={f.guid || f.company}>{f.company} (not open in Tally now)</option> : null}
                  {!f.company && !open.length ? <option value="">Waiting for a company to be opened</option> : null}
                  {open.map((c) => <option key={c.guid || c.name} value={c.guid || c.name}>{c.name}{c.books_from ? ` (books from ${dmy(c.books_from)})` : ""}</option>)}
                </Select>
              )}
            </Field>
            <div className="form-grid-3">
              <Field label="Sync every">
                {(p) => (
                  <Select {...p} value={f.interval} onChange={(e) => setF({ ...f, interval: e.target.value })}>
                    {[60, 120, 300, 600, 900, 1800, 3600].map((v) => <option key={v} value={v}>{v < 3600 ? `${v / 60} minute${v > 60 ? "s" : ""}` : "1 hour"}</option>)}
                  </Select>
                )}
              </Field>
              <Field label="Stale after">
                {(p) => (
                  <Select {...p} value={f.stale} onChange={(e) => setF({ ...f, stale: e.target.value })}>
                    {[3600, 4 * 3600, 12 * 3600, 86400, 2 * 86400, 7 * 86400].map((v) => <option key={v} value={v}>{v < 86400 ? `${v / 3600} hours` : `${v / 86400} day${v > 86400 ? "s" : ""}`}</option>)}
                  </Select>
                )}
              </Field>
              <Field label="Nightly full check (India time)">
                {(p) => (
                  <Select {...p} value={f.hour} onChange={(e) => setF({ ...f, hour: e.target.value })}>
                    {Array.from({ length: 24 }, (_, h) => <option key={h} value={h}>{String(h).padStart(2, "0")}:00</option>)}
                  </Select>
                )}
              </Field>
            </div>
            <label className="check">
              <input type="checkbox" checked={f.enabled} onChange={(e) => setF({ ...f, enabled: e.target.checked })} /> Sync automatically
            </label>
            <div className="panel-actions">
              <span />
              <Button type="submit" variant="primary" icon="approve" busy={busy}>Save</Button>
            </div>
          </form>
          <Dialog open={confirmReplace} size="sm" title="Switch to another Tally company?" onClose={() => setConfirmReplace(false)} footer={<><Button onClick={() => setConfirmReplace(false)}>Cancel</Button><Button variant="danger" busy={busy} onClick={() => save(null, true)}>Switch company</Button></>}>
            <p>This business already holds data copied from {l?.company_name}. Switching clears that copy and reads {f.company} from the start. Nothing in Tally changes.</p>
          </Dialog>
        </Card>
      ) : null}
      {l?.company_name && s.workspace.role_code === "owner" ? <PushSetting /> : null}
    </div>
  );
}

type OpenRow = { name: string; guid: string; books_from: string | null; business_id: string | null; business_name: string | null };
type BizRow = { id: string; name: string; tally_company: string | null; has_data: boolean; same_pc: boolean; other_pc: boolean; not_reached: boolean };
type CompaniesView = { pc: { name: string } | null; open: OpenRow[]; businesses: BizRow[]; can_create: boolean };
type Pick = { on: boolean; target: string; newName: string };
const NEW = "__new__";

/** Tick the Tally companies open on the Tally PC; each ticked one syncs into its own business. */
function SyncCompanies({ onChanged }: { onChanged: () => void }) {
  const s = useSession();
  const view = useLoad<CompaniesView>(s.ws("/tally/companies"));
  const [picks, setPicks] = useState<Record<string, Pick>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const { reload } = view;

  // The open companies change when Tally does; check again every 10 seconds.
  useEffect(() => {
    const t = setInterval(() => void reload(), 10000);
    return () => clearInterval(t);
  }, [reload]);

  const v = view.data;
  if (!v) return view.error ? <Banner tone="danger">{view.error}</Banner> : null;
  if (v.open.length === 0) return null;

  const here = s.workspace.id;
  // Businesses still free for a company: no Tally company yet, or one never synced.
  const free = v.businesses.filter((b) => !b.other_pc && (!b.tally_company || (!b.has_data && !v.open.some((o) => o.business_id === b.id))));
  const freeHereFirst = [...free].sort((a, b) => (a.id === here ? -1 : b.id === here ? 1 : a.name.localeCompare(b.name)));
  const waiting = v.open.filter((o) => !o.business_id);
  const notReached = v.businesses.filter((b) => b.not_reached);

  function defaultTarget(o: OpenRow): string {
    const same = free.find((b) => b.name.trim().toLowerCase() === o.name.trim().toLowerCase());
    if (same) return same.id;
    if (free.some((b) => b.id === here) && !Object.values(picks).some((p) => p.on && p.target === here)) return here;
    return v!.can_create ? NEW : (freeHereFirst[0]?.id ?? "");
  }
  function pick(o: OpenRow): Pick {
    return picks[o.guid] ?? { on: false, target: defaultTarget(o), newName: o.name };
  }
  function setPick(o: OpenRow, p: Partial<Pick>) {
    setPicks((x) => ({ ...x, [o.guid]: { ...pick(o), ...p } }));
  }

  const ticked = waiting.filter((o) => pick(o).on);
  const targets = ticked.map((o) => pick(o).target).filter((t) => t !== NEW);
  const clash = targets.find((t, i) => targets.indexOf(t) !== i);

  async function save() {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      const r = await bridge.api<{ results: { company: string; business_name: string; created: boolean }[] }>("POST", s.ws("/tally/companies"), {
        picks: ticked.map((o) => {
          const p = pick(o);
          return p.target === NEW ? { name: o.name, guid: o.guid, new_name: p.newName.trim() || o.name } : { name: o.name, guid: o.guid, business_id: p.target };
        }),
      });
      const made = r.results.filter((x) => x.created).map((x) => x.business_name);
      setDone(
        `${r.results.map((x) => x.company).join(", ")} now sync${r.results.length === 1 ? "s" : ""} from ${v!.pc?.name ?? "the Tally PC"}.` +
          (made.length ? ` New business${made.length > 1 ? "es" : ""}: ${made.join(", ")}.` : ""),
      );
      setPicks({});
      await s.refreshMe();
      await reload();
      onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card title="Tally companies on this PC">
      <p className="muted">Tick each company you want in Vahikosha. Each one syncs into its own business, all through one link to {v.pc?.name ?? "this Tally PC"}, one company after another.</p>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {done ? <Banner tone="success">{done}</Banner> : null}
      {notReached.length ? <Banner tone="warning" title="Tally not reached for">{notReached.map((b) => `${b.name} (${b.tally_company})`).join(", ")}. Open {notReached.length === 1 ? "that company" : "those companies"} in Tally on {v.pc?.name ?? "the Tally PC"}; the other companies keep syncing.</Banner> : null}
      <ul className="tally-cos">
        {v.open.map((o) => {
          const p = pick(o);
          const synced = !!o.business_id;
          return (
            <li key={o.guid} className={synced ? "synced" : p.on ? "on" : undefined}>
              <label className="check">
                <input type="checkbox" checked={synced || p.on} disabled={synced} onChange={(e) => setPick(o, { on: e.target.checked })} />
                <span>
                  <strong>{o.name}</strong>
                  {o.books_from ? <span className="muted"> · books from {dmy(o.books_from)}</span> : null}
                </span>
              </label>
              {synced ? (
                <Badge tone="success"><Icon name="sync-ok" size={16} /> {o.business_id === here ? "This business" : o.business_name}</Badge>
              ) : p.on ? (
                <div className="tally-co-target">
                  <Field label="Sync into">
                    {(fp) => (
                      <Select {...fp} value={p.target} onChange={(e) => setPick(o, { target: e.target.value })}>
                        {v.can_create ? <option value={NEW}>A new business</option> : null}
                        {freeHereFirst.map((b) => <option key={b.id} value={b.id}>{b.id === here ? `This business (${b.name})` : b.name}</option>)}
                      </Select>
                    )}
                  </Field>
                  {p.target === NEW ? (
                    <Field label="New business name">
                      {(fp) => <TextInput {...fp} value={p.newName} maxLength={200} onChange={(e) => setPick(o, { newName: e.target.value })} />}
                    </Field>
                  ) : null}
                </div>
              ) : null}
            </li>
          );
        })}
      </ul>
      {clash ? <Banner tone="warning">One business takes one Tally company. Choose a different business for each ticked company.</Banner> : null}
      {waiting.length ? (
        <div className="panel-actions">
          <span className="muted">{ticked.length ? `${ticked.length} ticked` : "Tick at least one company"}</span>
          <Button variant="primary" icon="sync-ok" busy={busy} disabled={!ticked.length || !!clash || ticked.some((o) => !pick(o).target)} onClick={save}>
            Sync ticked companies
          </Button>
        </div>
      ) : (
        <p className="muted">Every company open in Tally is synced. Open another company in Tally to add it here.</p>
      )}
    </Card>
  );
}

/** Owner only: allow "Push to Tally" for this business. Off by default. */
function PushSetting() {
  const s = useSession();
  const st = useLoad<{ push_enabled: boolean }>(s.ws("/tally/pushes"));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function set(enabled: boolean) {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("PUT", s.ws("/tally/push"), { enabled });
      await st.reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  const on = st.data?.push_enabled ?? false;
  return (
    <Card title="Push to Tally">
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <p>When this is on, an Accountant or the Owner can press “Push to Tally” on an entry, and only then is it sent to Tally. Nothing is ever written to Tally on its own, and an entry is never sent twice.</p>
      <p className="muted" style={{ marginTop: 8 }}>Turn it on after a test push to a test company works. Entries waiting for a push are in Payments &amp; Receivables, under Receipts &amp; payments.</p>
      <div className="toolbar" style={{ marginTop: 16 }}>
        {!st.data ? <Loading /> : on ? <><Badge tone="warning">On</Badge><Button size="sm" busy={busy} onClick={() => set(false)}>Turn off</Button></> : <><Badge>Off</Badge><Button size="sm" busy={busy} onClick={() => set(true)}>Turn on</Button></>}
      </div>
    </Card>
  );
}

/** Top-bar chip: the Tally connection state at a glance, refreshed every 30 seconds. */
export function TallyChip({ onOpen }: { onOpen: () => void }) {
  const s = useSession();
  const st = useLoad<Status>(s.ws("/tally"));
  const { reload } = st;
  useEffect(() => {
    const t = setInterval(() => void reload(), 30000);
    const now = () => void reload();
    window.addEventListener(TALLY_CHANGED, now);
    return () => {
      clearInterval(t);
      window.removeEventListener(TALLY_CHANGED, now);
    };
  }, [reload]);
  const d = st.data;
  let tone = "chip-off";
  let icon: IconName = "tally";
  let text = "Tally not connected";
  if (d?.link?.company_name) {
    if (!d.connector || !d.connector.online) [tone, icon, text] = ["chip-warn", "offline", "Tally PC offline"];
    else if (d.running) [tone, icon, text] = ["chip-ok", "sync-pending", "Tally syncing"];
    else if (d.last_run?.status === "failed") [tone, icon, text] = ["chip-warn", "stale-data", "Tally not reachable"];
    else if (d.freshness.state === "live") [tone, icon, text] = ["chip-ok", "sync-ok", "Tally live"];
    else if (d.freshness.state === "stale") [tone, icon, text] = ["chip-warn", "stale-data", "Tally data stale"];
    else if (d.freshness.state === "cached") [tone, icon, text] = ["chip-ok", "sync-ok", "Tally cached"];
    else [tone, icon, text] = ["chip-off", "sync-pending", "Tally not synced yet"];
  }
  const title = d?.freshness.last_success_at ? `Last good sync ${formatDateTime(d.freshness.last_success_at)}` : undefined;
  return (
    <button type="button" className={`chip ${tone}`} title={title} aria-label={text} onClick={onOpen}>
      <Icon name={icon} size={16} /> <span className="chip-text">{text}</span>
    </button>
  );
}

import { ShareBalanceDialog } from "./money/ShareBalance";
import { useEffect, useState, type ReactNode } from "react";
import { bridge } from "../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Icon, Loading, PageHeader, Select, Tabs } from "../../ui/kit";
import type { IconName } from "../../ui/icons";
import { Pager, SearchBox, Segmented, useDebounced } from "../../ui/list";
import { dmy, qty, rupees } from "../../ui/money";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import { FreshnessBadge, type Freshness } from "./Tally";
import { inr } from "./money/shared";

// All companies together: balances (to receive, to pay) and stock across every business of the
// organisation (each is one Tally company), with each company's share. To receive and to pay are
// always shown apart, never set off against each other. Only companies and parties the person
// may see are counted.

type Co = { id: string; name: string };
type CompanyRow = {
  id: string; name: string; included: boolean; current: boolean; owner: boolean; tally_company: string | null; freshness: Freshness;
  sees: { balances: boolean; stock: boolean; cost: boolean; parties: boolean };
};
type Overview = {
  companies: {
    company: Co; freshness: Freshness;
    receivable?: { total_paise: number; overdue_paise: number };
    payable?: { total_paise: number; overdue_paise: number; due_7_days_paise: number };
    stock?: { products: number; in_stock: number; low: number; out: number; value_paise?: number };
  }[];
  left_out: Co[];
  totals: { receivable?: { total_paise: number; overdue_paise: number }; payable?: { total_paise: number; overdue_paise: number; due_7_days_paise: number }; stock_value_paise?: number };
  parties_in_many: number;
};
type Share = { company: Co; party: { id: string | null; name: string; phone?: string | null }; pending_paise: number; overdue_paise: number; bills: number };
type BalanceRow = { name: string; pending_paise: number; overdue_paise: number; oldest_overdue_days: number; disputed: boolean; companies: Share[] };
type Balances = { parties: BalanceRow[]; total: number; by_company: { company: Co; pending_paise: number; overdue_paise: number }[]; total_paise: number; overdue_paise: number };
type Bill = { ledger: string; bill: string; pending_paise: number; side: "receivable" | "payable"; bill_date: string | null; due_date: string | null; overdue_days: number; disputed: boolean };
type PartyView = {
  name: string;
  members: { company: Co; party: { id: string; name: string; gstin: string | null; phone: string | null }; sees_balances: boolean; receivable_paise?: number; payable_paise?: number; overdue_paise?: number; bills?: Bill[] }[];
  totals: { receivable_paise: number; payable_paise: number };
};
type StockShare = { company: Co; product_id: string; name: string; unit: string | null; qty: number | null; value_paise?: number };
type StockRow = { name: string; product_id: string; unit: string | null; units_differ: boolean; total_qty: number | null; value_paise: number | null; low: boolean; companies: StockShare[] };
type Stock = { products: StockRow[]; total: number; companies: Co[]; sees_value: boolean; value_paise?: number };
type ProductView = {
  name: string; unit: string | null; total_qty: number | null;
  members: (StockShare & { in_tally: boolean; godowns: { godown: string; qty: number; value_paise?: number }[] })[];
};
type LinkRec = { id: string; name: string; company: Co };
type LinksResp = {
  groups: { name: string; members: (LinkRec & { why: string; can_unlink: boolean })[] }[];
  total_groups: number;
  suggestions: { a: LinkRec; b: LinkRec; why: string; can_decide: boolean }[];
};

type Tab = "overview" | "receivable" | "payable" | "stock" | "links";
type Open = { kind: "party" | "product"; id: string } | null;

export function AllCompanies() {
  const s = useSession();
  const list = useLoad<{ companies: CompanyRow[]; can_choose: boolean }>(s.ws("/companies"));
  const [tab, setTab] = useState<Tab>(s.tab === "receivable" || s.tab === "payable" || s.tab === "stock" || s.tab === "links" ? s.tab : "overview");
  const [open, setOpen] = useState<Open>(null);
  const [choosing, setChoosing] = useState(false);
  const [n, setN] = useState(0);
  const cos = list.data?.companies ?? [];
  const balances = cos.some((c) => c.included && c.sees.balances);
  const stock = cos.some((c) => c.included && c.sees.stock);
  const links = cos.some((c) => c.included && (c.sees.parties || c.sees.stock));
  const tabs: { id: Tab; label: string; icon: IconName }[] = [
    { id: "overview", label: "Overview", icon: "all-companies" },
    ...(balances ? [{ id: "receivable" as Tab, label: "To receive", icon: "receivables" as IconName }, { id: "payable" as Tab, label: "To pay", icon: "wallet" as IconName }] : []),
    ...(stock ? [{ id: "stock" as Tab, label: "Stock", icon: "inventory" as IconName }] : []),
    ...(links ? [{ id: "links" as Tab, label: "Same party in many companies", icon: "link" as IconName }] : []),
  ];
  const names = cos.filter((c) => c.included).map((c) => c.name);

  if (list.error) return <div className="page"><Banner tone="danger">{list.error}</Banner></div>;
  if (!list.data) return <Loading />;
  if (open) {
    return (
      <div className="page">
        {open.kind === "party" ? <CombinedParty id={open.id} onBack={() => setOpen(null)} /> : <CombinedProduct id={open.id} onBack={() => setOpen(null)} />}
      </div>
    );
  }
  return (
    <div className="page">
      <PageHeader
        title="All companies"
        subtitle={names.length ? `${names.join(", ")}: balances and stock added up, with each company's share.` : "No company counts in All companies."}
        actions={list.data.can_choose ? <Button icon="administration" onClick={() => setChoosing(true)}>Choose companies</Button> : undefined}
      />
      <Tabs tabs={tabs} value={tab} onChange={(t) => setTab(t)} label="All companies" />
      <div key={`${tab}|${n}`}>
        {tab === "overview" ? <OverviewTab onTab={setTab} /> : tab === "receivable" || tab === "payable" ? (
          <BalancesTab side={tab} companies={cos.filter((c) => c.included && c.sees.balances).map(({ id, name }) => ({ id, name }))} onOpen={(id) => setOpen({ kind: "party", id })} />
        ) : tab === "stock" ? (
          <StockTab onOpen={(id) => setOpen({ kind: "product", id })} />
        ) : (
          <LinksTab companies={cos} onOpen={(kind, id) => setOpen({ kind, id })} />
        )}
      </div>
      <ChooseDialog open={choosing} companies={cos} onClose={() => setChoosing(false)} onSaved={() => { setChoosing(false); void list.reload(); setN((x) => x + 1); }} />
    </div>
  );
}

// ---------- overview ----------

function Tile({ icon, label, value, note, onClick }: { icon: IconName; label: string; value: string; note?: ReactNode; onClick?: () => void }) {
  const body = (
    <div className="stat">
      <span className="stat-head"><Icon name={icon} size={16} /> {label}</span>
      <span className="stat-value num">{value}</span>
      {note ? <span className="cell-sub">{note}</span> : null}
    </div>
  );
  return <Card className={onClick ? "card-link" : undefined}>{onClick ? <button type="button" className="tile-btn" onClick={onClick}>{body}</button> : body}</Card>;
}

export function OverviewTab({ onTab }: { onTab: (t: Tab) => void }) {
  const s = useSession();
  const o = useLoad<Overview>(s.ws("/companies/overview"));
  if (o.error) return <Banner tone="danger">{o.error}</Banner>;
  if (!o.data) return <Loading />;
  const d = o.data;
  const anyBalances = d.companies.some((c) => c.receivable);
  const anyStock = d.companies.some((c) => c.stock);
  const anyValue = d.companies.some((c) => c.stock?.value_paise != null);
  return (
    <div className="form">
      <div className="grid-cards">
        {d.totals.receivable ? (
          <Tile icon="receivables" label="To receive, all companies" value={inr(d.totals.receivable.total_paise)} onClick={() => onTab("receivable")}
            note={d.totals.receivable.overdue_paise ? `${inr(d.totals.receivable.overdue_paise)} overdue` : "Nothing overdue"} />
        ) : null}
        {d.totals.payable ? (
          <Tile icon="wallet" label="To pay, all companies" value={inr(d.totals.payable.total_paise)} onClick={() => onTab("payable")}
            note={d.totals.payable.due_7_days_paise ? `${inr(d.totals.payable.due_7_days_paise)} due in the next 7 days` : "Nothing due this week"} />
        ) : null}
        {d.totals.stock_value_paise != null ? <Tile icon="inventory" label="Stock value, all companies" value={inr(d.totals.stock_value_paise)} onClick={() => onTab("stock")} note="At Tally's closing value" /> : null}
        {d.parties_in_many ? <Tile icon="link" label="Parties in more than one company" value={String(d.parties_in_many)} onClick={() => onTab("links")} note="Their balances are added up" /> : null}
      </div>
      {d.totals.receivable && d.totals.payable ? <p className="cell-sub">To receive and to pay are shown separately. They are not set off against each other.</p> : null}
      <Card title="By company">
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Company</th>
                {anyBalances ? <><th className="num-col">To receive</th><th className="num-col hide-sm">Overdue</th><th className="num-col">To pay</th></> : null}
                {anyStock ? <th className="num-col hide-sm">Products in stock</th> : null}
                {anyValue ? <th className="num-col hide-sm">Stock value</th> : null}
                <th className="hide-sm">Tally data</th>
              </tr>
            </thead>
            <tbody>
              {d.companies.map((c) => (
                <tr key={c.company.id}>
                  <td>
                    <button type="button" className="link-btn cell-main" onClick={() => s.openCompany(c.company.id, "dashboard")}>{c.company.name}</button>
                  </td>
                  {anyBalances ? (
                    c.receivable && c.payable ? (
                      <>
                        <td className="num num-col">{rupees(c.receivable.total_paise)}</td>
                        <td className="num num-col hide-sm">{c.receivable.overdue_paise ? rupees(c.receivable.overdue_paise) : "—"}</td>
                        <td className="num num-col">{rupees(c.payable.total_paise)}</td>
                      </>
                    ) : <td colSpan={3} className="cell-sub">You do not see balances here</td>
                  ) : null}
                  {anyStock ? <td className="num num-col hide-sm">{c.stock ? `${c.stock.in_stock} of ${c.stock.products}` : "—"}</td> : null}
                  {anyValue ? <td className="num num-col hide-sm">{c.stock?.value_paise != null ? rupees(c.stock.value_paise) : "—"}</td> : null}
                  <td className="hide-sm"><FreshnessBadge f={c.freshness} /></td>
                </tr>
              ))}
            </tbody>
            {d.companies.length > 1 ? (
              <tfoot>
                <tr>
                  <th>Total</th>
                  {anyBalances ? (
                    <>
                      <th className="num num-col">{d.totals.receivable ? rupees(d.totals.receivable.total_paise) : "—"}</th>
                      <th className="num num-col hide-sm">{d.totals.receivable?.overdue_paise ? rupees(d.totals.receivable.overdue_paise) : "—"}</th>
                      <th className="num num-col">{d.totals.payable ? rupees(d.totals.payable.total_paise) : "—"}</th>
                    </>
                  ) : null}
                  {anyStock ? <th className="num num-col hide-sm">{d.companies.reduce((t, c) => t + (c.stock?.in_stock ?? 0), 0)}</th> : null}
                  {anyValue ? <th className="num num-col hide-sm">{d.totals.stock_value_paise != null ? rupees(d.totals.stock_value_paise) : "—"}</th> : null}
                  <th className="hide-sm" />
                </tr>
              </tfoot>
            ) : null}
          </table>
        </div>
        <p className="cell-sub">Press a company to open it on its own.</p>
      </Card>
      {d.left_out.length ? <Banner tone="info" title="Left out of the totals">{d.left_out.map((c) => c.name).join(", ")}. The Owner can change this with Choose companies.</Banner> : null}
    </div>
  );
}

// ---------- to receive / to pay ----------

const LIMIT = 50;

export function BalancesTab({ side, companies: all, onOpen }: { side: "receivable" | "payable"; companies: Co[]; onOpen: (partyId: string) => void }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [overdue, setOverdue] = useState(false);
  const [company, setCompany] = useState("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, overdue, company]);
  const qs = new URLSearchParams({ side, q: dq, limit: String(LIMIT), offset: String(offset) });
  if (overdue) qs.set("overdue", "true");
  if (company) qs.set("company", company);
  const r = useLoad<Balances>(s.ws(`/companies/balances?${qs}`));
  const word = side === "receivable" ? "to receive" : "to pay";
  const companies = company ? all.filter((c) => c.id === company) : all;
  const many = companies.length > 1;
  return (
    <div className="form">
      {r.data ? (
        <div className="grid-cards">
          <Tile icon={side === "receivable" ? "receivables" : "wallet"} label={`Total ${word}`} value={inr(r.data.total_paise)} note={r.data.overdue_paise ? `${inr(r.data.overdue_paise)} overdue` : "Nothing overdue"} />
          {r.data.by_company.map((c) => (
            <Tile key={c.company.id} icon="workspace" label={c.company.name} value={inr(c.pending_paise)} note={c.overdue_paise ? `${inr(c.overdue_paise)} overdue` : "Nothing overdue"} />
          ))}
        </div>
      ) : null}
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search party" />
        <div className="filters">
          {all.length > 1 ? <CompanyFilter companies={all} value={company} onChange={setCompany} /> : null}
          <label className="check"><input type="checkbox" checked={overdue} onChange={(e) => setOverdue(e.target.checked)} /> Overdue only</label>
        </div>
      </div>
      {r.error ? <Banner tone="danger">{r.error}</Banner> : !r.data ? <Loading /> : r.data.total === 0 ? (
        <EmptyState icon={side === "receivable" ? "receivables" : "wallet"} title={dq || overdue ? "Nothing matches" : `Nothing ${word}`} />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Party</th>
                  {many ? companies.map((c) => <th key={c.id} className="num-col hide-sm">{c.name}</th>) : null}
                  <th className="num-col">{many ? "Total" : "Pending"}</th>
                  <th className="num-col hide-sm">Overdue</th>
                  <th className="hide-sm">Oldest overdue</th>
                </tr>
              </thead>
              <tbody>
                {r.data.parties.map((p, i) => {
                  const id = p.companies.find((c) => c.party.id)?.party.id ?? null;
                  return (
                    <tr key={`${p.name}|${i}`}>
                      <td>
                        {id ? <button type="button" className="link-btn cell-main" onClick={() => onOpen(id)}>{p.name}</button> : <span className="cell-main">{p.name}</span>}
                        <div className="cell-sub">
                          {p.companies.length > 1 ? <Badge tone="info">In {p.companies.length} companies</Badge> : <span>{p.companies[0]?.company.name}</span>}{" "}
                          {p.disputed ? <Badge tone="warning">Disputed bill</Badge> : null}
                          {p.companies.length > 1 ? <span className="show-sm-inline"> {p.companies.map((c) => `${c.company.name} ${inr(c.pending_paise)}`).join(" · ")}</span> : null}
                        </div>
                      </td>
                      {many ? companies.map((c) => {
                        const x = p.companies.find((y) => y.company.id === c.id);
                        return <td key={c.id} className="num num-col hide-sm">{x ? rupees(x.pending_paise) : "—"}</td>;
                      }) : null}
                      <td className="num num-col">{rupees(p.pending_paise)}</td>
                      <td className="num num-col hide-sm">{p.overdue_paise ? rupees(p.overdue_paise) : "—"}</td>
                      <td className="hide-sm">{p.oldest_overdue_days ? `${p.oldest_overdue_days} days` : "—"}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={r.data.total} onChange={setOffset} />
        </>
      )}
    </div>
  );
}

/** On a "together" screen: all chosen companies in one window (the default), or only the
 *  business you are in, with its own filters. */
export function TogetherSwitch({ value, onChange }: { value: "all" | "one"; onChange: (v: "all" | "one") => void }) {
  const s = useSession();
  return (
    <Segmented label="Show" value={value} onChange={onChange}
      options={[{ id: "all", label: `All companies (${s.groupCompanies.length})` }, { id: "one", label: `Only ${s.workspace.name}` }]} />
  );
}

/** The company filter of the "together" screens: all chosen companies, or one of them. */
export function CompanyFilter({ companies, value, onChange }: { companies: Co[]; value: string; onChange: (id: string) => void }) {
  return (
    <>
      <label className="sr-only" htmlFor="co-filter">Company</label>
      <Select id="co-filter" value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">All companies</option>
        {companies.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
      </Select>
    </>
  );
}

type TogetherShare = { company: Co; party: { id: string; name: string; code: string | null; gstin: string | null; phone: string | null; city: string | null; in_tally: boolean }; receivable_paise: number | null; payable_paise: number | null; overdue_paise: number | null };
type TogetherRow = { name: string; receivable_paise: number | null; payable_paise: number | null; overdue_paise: number | null; oldest_days: number | null; oldest_overdue_days: number | null; companies: TogetherShare[] };

/** Every party of the chosen companies in one list ("All companies together"): each party once,
 *  with each company's amount, the totals, the oldest bill and what is overdue. */
export function TogetherParties({ onOpen }: { onOpen: (partyId: string) => void }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [company, setCompany] = useState("");
  const [due, setDue] = useState("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, company, due]);
  const qs = new URLSearchParams({ q: dq, limit: String(LIMIT), offset: String(offset) });
  if (company) qs.set("company", company);
  if (due) (qs.set("due", due), qs.set("sort", "receivable"));
  const r = useLoad<{ parties: TogetherRow[]; total: number; companies: Co[] }>(s.ws(`/companies/parties?${qs}`));
  const cos = r.data?.companies ?? [];
  const many = cos.length > 1;
  const money = !!r.data?.parties.some((p) => p.receivable_paise != null);
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search name, code, GSTIN, phone or city" />
        <div className="filters">
          <CompanyFilter companies={s.groupCompanies} value={company} onChange={setCompany} />
          <label className="sr-only" htmlFor="tp-due">Show</label>
          <Select id="tp-due" value={due} onChange={(e) => setDue(e.target.value)}>
            <option value="">All parties</option>
            <option value="receivable">They owe us</option>
            <option value="payable">We owe them</option>
          </Select>
        </div>
      </div>
      {r.error ? <Banner tone="danger">{r.error}</Banner> : !r.data ? <Loading /> : r.data.total === 0 ? (
        <EmptyState icon="parties" title="No party matches" />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Party</th>
                  {money && many ? cos.map((c) => <th key={c.id} className="num-col hide-sm">{c.name}</th>) : null}
                  {money ? <><th className="num-col">They owe us</th><th className="num-col hide-sm">We owe them</th><th className="num-col hide-sm">Overdue</th><th className="hide-sm">Oldest bill</th></> : null}
                </tr>
              </thead>
              <tbody>
                {r.data.parties.map((p, i) => {
                  const first = p.companies[0]?.party;
                  return (
                    <tr key={`${p.name}|${i}`}>
                      <td>
                        <button type="button" className="link-btn cell-main" onClick={() => first && onOpen(first.id)}>{p.name}</button>
                        <div className="cell-sub">
                          {p.companies.length > 1 ? <Badge tone="info">In {p.companies.length} companies</Badge> : <span>{p.companies[0]?.company.name}</span>}
                          {first?.code ? <span className="mono"> · {first.code}</span> : null}
                          {first?.city ? <span> · {first.city}</span> : null}
                          {money && p.companies.length > 1 ? <span className="show-sm-inline"> {p.companies.map((c) => `${c.company.name} ${inr(c.receivable_paise ?? 0)}`).join(" · ")}</span> : null}
                        </div>
                      </td>
                      {money && many ? cos.map((c) => {
                        const x = p.companies.find((y) => y.company.id === c.id);
                        return (
                          <td key={c.id} className="num num-col hide-sm">
                            {!x ? "—" : x.receivable_paise == null ? <span className="cell-sub">Not shown</span> : (
                              <>{x.receivable_paise ? rupees(x.receivable_paise) : "—"}{x.payable_paise ? <div className="cell-sub">We owe {rupees(x.payable_paise)}</div> : null}</>
                            )}
                          </td>
                        );
                      }) : null}
                      {money ? (
                        <>
                          <td className="num num-col">{p.receivable_paise ? rupees(p.receivable_paise) : "—"}</td>
                          <td className="num num-col hide-sm">{p.payable_paise ? rupees(p.payable_paise) : "—"}</td>
                          <td className="num num-col hide-sm">{p.overdue_paise ? rupees(p.overdue_paise) : "—"}</td>
                          <td className="hide-sm">{p.oldest_days ? `${p.oldest_days} days` : "—"}{p.oldest_overdue_days ? <div className="cell-sub">{p.oldest_overdue_days} days overdue</div> : null}</td>
                        </>
                      ) : null}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={r.data.total} onChange={setOffset} />
          {money ? <p className="cell-sub">They owe us and we owe them are shown separately, never set off.</p> : null}
        </>
      )}
    </div>
  );
}

// ---------- one party across the companies ----------

export function CombinedParty({ id, onBack, backLabel = "All companies" }: { id: string; onBack: () => void; backLabel?: string }) {
  const s = useSession();
  const p = useLoad<PartyView>(s.ws(`/companies/parties/${id}`));
  const [sharing, setSharing] = useState(false);
  if (p.error) return <><Button variant="ghost" icon="back" onClick={onBack}>{backLabel}</Button><Banner tone="danger">{p.error}</Banner></>;
  if (!p.data) return <Loading />;
  const d = p.data;
  const sees = d.members.some((m) => m.sees_balances);
  return (
    <div className="form">
      <div><Button variant="ghost" icon="back" onClick={onBack}>{backLabel}</Button></div>
      <PageHeader title={d.name} subtitle={d.members.length > 1 ? `In ${d.members.length} companies: ${d.members.map((m) => m.company.name).join(", ")}` : d.members[0]?.company.name}
        actions={sees ? <Button variant="primary" icon="whatsapp" onClick={() => setSharing(true)}>Share balance</Button> : undefined} />
      <ShareBalanceDialog partyId={id} open={sharing} onClose={() => setSharing(false)} />
      {sees ? (
        <>
          <div className="grid-cards">
            <Tile icon="receivables" label="They owe you, all companies" value={inr(d.totals.receivable_paise)} />
            <Tile icon="wallet" label="You owe them, all companies" value={inr(d.totals.payable_paise)} />
          </div>
          {d.totals.receivable_paise && d.totals.payable_paise ? <p className="cell-sub">Shown separately. The two are not set off against each other.</p> : null}
        </>
      ) : null}
      {d.members.map((m) => (
        <Card
          key={m.party.id}
          title={m.company.name}
          actions={<Button size="sm" variant="ghost" icon="forward" onClick={() => s.openCompany(m.company.id, "parties", { party: m.party.id })}>Open in {m.company.name}</Button>}
        >
          <div className="cell-sub">
            {m.party.name !== d.name ? <>Named “{m.party.name}” here. </> : null}
            {m.party.gstin ? <>GSTIN {m.party.gstin}. </> : null}
            {m.party.phone ? <>Phone {m.party.phone}.</> : null}
          </div>
          {m.sees_balances ? (
            <>
              <div className="ageing-head">
                <div className="stat"><span className="stat-head">They owe you</span><span className="stat-value num">{inr(m.receivable_paise ?? 0)}</span></div>
                <div className="stat"><span className="stat-head">You owe them</span><span className="stat-value num">{inr(m.payable_paise ?? 0)}</span></div>
                {m.overdue_paise ? <div className="stat"><span className="stat-head">Overdue</span><span className="stat-value num">{inr(m.overdue_paise)}</span></div> : null}
              </div>
              {m.bills?.length ? (
                <div className="table-wrap">
                  <table className="table">
                    <thead><tr><th>Bill</th><th className="hide-sm">Bill date</th><th>Due</th><th>Side</th><th className="num-col">Pending</th></tr></thead>
                    <tbody>
                      {m.bills.map((b) => (
                        <tr key={`${b.side}|${b.bill}`}>
                          <td className="mono">{b.bill || "On account"} {b.disputed ? <Badge tone="warning">Disputed</Badge> : null}</td>
                          <td className="num hide-sm">{dmy(b.bill_date)}</td>
                          <td className="num">{dmy(b.due_date)} {b.overdue_days ? <Badge tone="danger">{b.overdue_days} days overdue</Badge> : null}</td>
                          <td>{b.side === "receivable" ? "They owe" : "We owe"}</td>
                          <td className="num num-col">{rupees(b.pending_paise)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : <p className="cell-sub">No pending bills in this company.</p>}
            </>
          ) : <p className="cell-sub">You do not see balances in this company.</p>}
        </Card>
      ))}
    </div>
  );
}

// ---------- stock ----------

function StockTab({ onOpen }: { onOpen: (productId: string) => void }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [filter, setFilter] = useState<"" | "in" | "low" | "out">("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, filter]);
  const r = useLoad<Stock>(s.ws(`/companies/stock?${new URLSearchParams({ q: dq, stock: filter, limit: String(LIMIT), offset: String(offset) })}`));
  const cos = r.data?.companies ?? [];
  const many = cos.length > 1;
  return (
    <div className="form">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search product, other name or barcode" />
        <div className="filters">
          <Segmented label="Stock" value={filter} onChange={setFilter} options={[{ id: "", label: "All" }, { id: "in", label: "In stock" }, { id: "low", label: "Low" }, { id: "out", label: "Out of stock" }]} />
        </div>
      </div>
      {r.data?.value_paise != null ? <p className="cell-sub">Stock value of all companies: <b className="num">{inr(r.data.value_paise)}</b></p> : null}
      {r.error ? <Banner tone="danger">{r.error}</Banner> : !r.data ? <Loading /> : r.data.total === 0 ? (
        <EmptyState icon="inventory" title={dq || filter ? "Nothing matches" : "No products yet"} />
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Product</th>
                  {many ? cos.map((c) => <th key={c.id} className="num-col hide-sm">{c.name}</th>) : null}
                  <th className="num-col">{many ? "Total" : "In stock"}</th>
                  {r.data.sees_value ? <th className="num-col hide-sm">Value</th> : null}
                </tr>
              </thead>
              <tbody>
                {r.data.products.map((p) => (
                  <tr key={p.product_id}>
                    <td>
                      <button type="button" className="link-btn cell-main" onClick={() => onOpen(p.product_id)}>{p.name}</button>
                      <div className="cell-sub">
                        {p.companies.length > 1 ? <Badge tone="info">In {p.companies.length} companies</Badge> : <span>{p.companies[0]?.company.name}</span>}{" "}
                        {p.low ? <Badge tone="warning">Low stock</Badge> : null}
                      </div>
                    </td>
                    {many ? cos.map((c) => {
                      const x = p.companies.find((y) => y.company.id === c.id);
                      return <td key={c.id} className="num num-col hide-sm">{x ? (x.qty == null ? "Not in Tally" : qty(x.qty, x.unit)) : "—"}</td>;
                    }) : null}
                    <td className="num num-col">{p.total_qty != null ? qty(p.total_qty, p.unit) : p.units_differ ? <span className="cell-sub">Units differ</span> : "—"}</td>
                    {r.data!.sees_value ? <td className="num num-col hide-sm">{p.value_paise != null ? rupees(p.value_paise) : "—"}</td> : null}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={r.data.total} onChange={setOffset} />
        </>
      )}
    </div>
  );
}

function CombinedProduct({ id, onBack, backLabel = "All companies" }: { id: string; onBack: () => void; backLabel?: string }) {
  const s = useSession();
  const p = useLoad<ProductView>(s.ws(`/companies/products/${id}`));
  if (p.error) return <><Button variant="ghost" icon="back" onClick={onBack}>{backLabel}</Button><Banner tone="danger">{p.error}</Banner></>;
  if (!p.data) return <Loading />;
  const d = p.data;
  return (
    <div className="form">
      <div><Button variant="ghost" icon="back" onClick={onBack}>{backLabel}</Button></div>
      <PageHeader title={d.name} subtitle={d.total_qty != null ? `${qty(d.total_qty, d.unit)} in all companies` : d.members.length > 1 ? "The companies count this product in different units, so there is no single total." : undefined} />
      {d.members.map((m) => (
        <Card key={m.product_id} title={m.company.name}
          actions={<Button size="sm" variant="ghost" icon="forward" onClick={() => s.openCompany(m.company.id, "inventory", { product: m.product_id })}>Open in {m.company.name}</Button>}>
          <div className="ageing-head">
            <div className="stat"><span className="stat-head">In stock</span><span className="stat-value num">{m.qty == null ? "Not in Tally" : qty(m.qty, m.unit)}</span></div>
            {m.value_paise != null ? <div className="stat"><span className="stat-head">Value</span><span className="stat-value num">{inr(m.value_paise)}</span></div> : null}
          </div>
          {m.name !== d.name ? <p className="cell-sub">Named “{m.name}” here.</p> : null}
          {m.godowns.length ? (
            <div className="table-wrap">
              <table className="table">
                <thead><tr><th>Godown</th><th className="num-col">Quantity</th>{m.value_paise != null ? <th className="num-col">Value</th> : null}</tr></thead>
                <tbody>
                  {m.godowns.map((g) => (
                    <tr key={g.godown}><td>{g.godown}</td><td className="num num-col">{qty(g.qty, m.unit)}</td>{m.value_paise != null ? <td className="num num-col">{g.value_paise != null ? rupees(g.value_paise) : "—"}</td> : null}</tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null}
        </Card>
      ))}
    </div>
  );
}

// ---------- linking the same party or product ----------

function LinksTab({ companies, onOpen }: { companies: CompanyRow[]; onOpen: (kind: "party" | "product", id: string) => void }) {
  const s = useSession();
  const canParties = companies.some((c) => c.included && c.sees.parties);
  const [kind, setKind] = useState<"party" | "product">(canParties ? "party" : "product");
  const [q, setQ] = useState("");
  const dq = useDebounced(q);
  const r = useLoad<LinksResp>(s.ws(`/companies/links?${new URLSearchParams({ kind, q: dq })}`));
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const word = kind === "party" ? "party" : "product";
  const act = async (key: string, body: object) => {
    setBusy(key);
    setErr(null);
    try {
      await bridge.api("POST", s.ws("/companies/links"), { kind, ...body });
      await r.reload();
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setBusy(null);
    }
  };
  const recLabel = (x: LinkRec) => (
    <span>
      <button type="button" className="link-btn cell-main" onClick={() => onOpen(kind, x.id)}>{x.name}</button>
      <span className="cell-sub"> in {x.company.name}</span>
    </span>
  );
  return (
    <div className="form">
      <p className="cell-sub">
        {kind === "party"
          ? "Parties are linked by themselves when the GSTIN or a mobile number is the same. Parties with the same name are shown below for you to check."
          : "Products are linked by themselves when the name, barcode or another name is the same."}{" "}
        Linked records are added up in All companies. Nothing changes in Tally.
      </p>
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder={`Search ${word}`} />
        {canParties && companies.some((c) => c.included && c.sees.stock) ? (
          <div className="filters">
            <Segmented label="What" value={kind} onChange={setKind} options={[{ id: "party", label: "Parties" }, { id: "product", label: "Products" }]} />
          </div>
        ) : null}
      </div>
      {err ? <Banner tone="danger">{err}</Banner> : null}
      {r.error ? <Banner tone="danger">{r.error}</Banner> : !r.data ? <Loading /> : (
        <>
          {r.data.suggestions.length ? (
            <Card title={`Same name, please check (${r.data.suggestions.length})`}>
              <ul className="fu-list">
                {r.data.suggestions.map((x) => {
                  const key = `${x.a.id}|${x.b.id}`;
                  return (
                    <li key={key} className="fu-row">
                      <div className="fu-main">
                        <span>{recLabel(x.a)} and {recLabel(x.b)}</span>
                        <span className="cell-sub">{x.why}. Is this the same {word}?</span>
                      </div>
                      {x.can_decide ? (
                        <div className="row-actions">
                          <Button size="sm" variant="primary" icon="link" busy={busy === key + "s"} onClick={() => void act(key + "s", { a: x.a.id, b: x.b.id, decision: "same" })}>Same {word}</Button>
                          <Button size="sm" variant="ghost" icon="link-off" busy={busy === key + "d"} onClick={() => void act(key + "d", { a: x.a.id, b: x.b.id, decision: "different" })}>Not the same</Button>
                        </div>
                      ) : <span className="cell-sub">Ask the Owner or Accountant</span>}
                    </li>
                  );
                })}
              </ul>
            </Card>
          ) : null}
          <Card title={`Linked across companies (${r.data.total_groups})`}>
            {r.data.groups.length === 0 ? (
              <p className="cell-sub">No {word} is linked across companies{dq ? " with this name" : ""} yet.</p>
            ) : (
              <ul className="fu-list">
                {r.data.groups.map((g) => (
                  <li key={g.members.map((m) => m.id).join("|")} className="fu-row">
                    <div className="fu-main">
                      <span className="cell-main">{g.name}</span>
                      {g.members.map((m) => (
                        <span key={m.id} className="cell-sub">
                          {recLabel(m)} · {m.why}{" "}
                          {m.can_unlink ? <Button size="sm" variant="ghost" icon="link-off" busy={busy === m.id} onClick={() => void act(m.id, { unlink: m.id })}>Unlink</Button> : null}
                        </span>
                      ))}
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </>
      )}
    </div>
  );
}

// ---------- the Owner's choice ----------

function ChooseDialog({ open, companies, onClose, onSaved }: { open: boolean; companies: CompanyRow[]; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const [on, setOn] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    if (open) setOn(Object.fromEntries(companies.map((c) => [c.id, c.included])));
  }, [open, companies]);
  const save = async () => {
    setBusy(true);
    setErr(null);
    try {
      await bridge.api("PUT", s.ws("/companies"), { included: companies.filter((c) => on[c.id]).map((c) => c.id) });
      onSaved();
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} title="Which companies count in All companies" onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} onClick={() => void save()}>Save</Button></>}>
      <p className="cell-sub">Ticked companies are added up. A company left out still works as usual on its own.</p>
      {err ? <Banner tone="danger">{err}</Banner> : null}
      <ul className="fu-list">
        {companies.map((c) => (
          <li key={c.id} className="fu-row">
            <label className="check">
              <input type="checkbox" checked={!!on[c.id]} disabled={!c.owner} onChange={(e) => setOn((x) => ({ ...x, [c.id]: e.target.checked }))} />{" "}
              {c.name}{c.tally_company && c.tally_company !== c.name ? <span className="cell-sub"> (Tally: {c.tally_company})</span> : null}
              {!c.owner ? <span className="cell-sub"> · only its Owner can change this</span> : null}
            </label>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

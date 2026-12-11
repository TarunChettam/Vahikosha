import { FormEvent, useEffect, useId, useState, type ReactNode } from "react";
import { bridge } from "../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Icon, Loading, PageHeader, Select, Tabs, TextInput } from "../../ui/kit";
import { Attachments } from "./attachments/Attachments";
import { Pager, SearchBox, useDebounced } from "../../ui/list";
import { dmy, drCr, rupees } from "../../ui/money";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import { PartyPricingCard, PartyProductsTab } from "./products/prices";
import { FreshnessBadge, type Freshness } from "./Tally";
import { EntryDialog, EntryView } from "./money/Entries";
import { ShareBalanceDialog } from "./money/ShareBalance";
import { CombinedParty, TogetherParties, TogetherSwitch } from "./AllCompanies";
import { PartyOrders } from "./sales/Sales";
import { PartySchemes } from "./sales/Schemes";
import { PartyVisits } from "./visits/PartyVisits";
import {
  Ageing, AgeingBars, BillRow, CloseFollowUpDialog, FollowUp, FollowUpDialog, FollowUpRow, inr, Lists, toPaise,
} from "./money/shared";

// Parties: one profile for every customer, dealer, supplier, transporter and service partner.
// Parties linked to Tally take their name, GSTIN, address and phone from Tally.

const ROLE_LABEL: Record<string, string> = { customer: "Customer", dealer: "Dealer", supplier: "Supplier", transporter: "Transporter", service_partner: "Service partner" };

type Party = {
  id: string; name: string; source: "tally" | "vahikosha"; roles: string[];
  tally: { linked: boolean; found: boolean; ledger: string | null; group: string | null; deleted_in_tally: boolean; closing_paise: number | null; credit_period: string | null; parent_for_new: string | null };
  gstin: string | null; state: string | null; address: string | null; pincode: string | null; phone: string | null; email: string | null; pan: string | null;
  credit_days: number | null; credit_limit_paise: number | null; group: { id: string; name: string } | null; territory: { id: string; name: string } | null;
  salesperson: { id: string; name: string } | null; collector: { id: string; name: string } | null; notes: string | null; archived: boolean; version: number;
  receivable_paise?: number; payable_paise?: number;
  /** Party code (route code - city - count): Vahikosha's, else the Tally ledger's alias. */
  code: string | null; code_in_tally: string | null; route_code: string | null; city: string | null; ledger_waiting: boolean;
};
type Contact = { id: string; name: string; designation: string | null; mobile: string | null; phone: string | null; email: string | null; whatsapp: boolean; is_primary: boolean };
type PartyDetail = Party & { contacts: Contact[]; receivable?: Ageing; payable?: Ageing; received_not_in_tally_paise?: number; open: { promises: number; disputes: number; follow_ups: number } };

export function Parties() {
  const s = useSession();
  const [view, setView] = useState<"all" | "one">("all");
  const [combined, setCombined] = useState<string | null>(null);
  if (s.partyId) return <PartyPage id={s.partyId} onBack={() => s.openParty(null)} />;
  // All companies together (the Owner's setting): every chosen company's parties in one window.
  if (s.together && view === "all") {
    if (combined) return <div className="page"><CombinedParty id={combined} backLabel="Parties" onBack={() => setCombined(null)} /></div>;
    return (
      <div className="page">
        <PageHeader title="Parties" subtitle={`All companies together: ${s.groupCompanies.map((c) => c.name).join(", ")}. Each party once, with each company's amount.`}
          actions={<TogetherSwitch value={view} onChange={setView} />} />
        <TogetherParties onOpen={setCombined} />
      </div>
    );
  }
  return <PartyList switcher={s.together ? <TogetherSwitch value={view} onChange={setView} /> : null} />;
}

const LIMIT = 50;

function PartyList({ switcher }: { switcher?: ReactNode }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [role, setRole] = useState("");
  const [group, setGroup] = useState("");
  const [territory, setTerritory] = useState("");
  const [person, setPerson] = useState("");
  const [due, setDue] = useState("");
  const [archived, setArchived] = useState(false);
  const [offset, setOffset] = useState(0);
  const [creating, setCreating] = useState(false);
  const [managing, setManaging] = useState(false);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, role, group, territory, person, due, archived]);
  const lists = useLoad<Lists>(s.ws("/party-lists"));
  const params = new URLSearchParams({ q: dq, role, group_id: group, territory_id: territory, person, limit: String(LIMIT), offset: String(offset), sort: due ? "receivable" : "name" });
  if (due) params.set("due", due);
  if (archived) params.set("archived", "true");
  const list = useLoad<{ parties: Party[]; total: number }>(s.ws(`/parties?${params}`));
  const money = s.can("receivables");
  const canEditLists = s.scope("parties", "edit") === "workspace";

  return (
    <div className="page">
      <PageHeader
        title="Parties"
        subtitle="Customers, dealers, suppliers, transporters and service partners. Parties in Tally appear here on their own after each sync."
        actions={
          <>
            {switcher}
            {canEditLists ? <Button icon="party-group" onClick={() => setManaging(true)}>Groups and territories</Button> : null}
            {s.can("parties", "create") ? <Button variant="primary" icon="add" onClick={() => setCreating(true)}>New party</Button> : null}
          </>
        }
      />
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search name, code, phone, GSTIN or contact" />
        <div className="filters">
          <label className="sr-only" htmlFor="f-role">Role</label>
          <Select id="f-role" value={role} onChange={(e) => setRole(e.target.value)}>
            <option value="">All roles</option>
            {Object.entries(ROLE_LABEL).map(([k, v]) => <option key={k} value={k}>{v}</option>)}
          </Select>
          {lists.data?.groups.length ? (
            <>
              <label className="sr-only" htmlFor="f-group">Party group</label>
              <Select id="f-group" value={group} onChange={(e) => setGroup(e.target.value)}>
                <option value="">All groups</option>
                {lists.data.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </Select>
            </>
          ) : null}
          {lists.data?.territories.length ? (
            <>
              <label className="sr-only" htmlFor="f-terr">Territory</label>
              <Select id="f-terr" value={territory} onChange={(e) => setTerritory(e.target.value)}>
                <option value="">All territories</option>
                {lists.data.territories.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
              </Select>
            </>
          ) : null}
          {s.scope("parties", "view") === "workspace" && lists.data ? (
            <>
              <label className="sr-only" htmlFor="f-person">Person in charge</label>
              <Select id="f-person" value={person} onChange={(e) => setPerson(e.target.value)}>
                <option value="">Anyone in charge</option>
                {lists.data.people.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
              </Select>
            </>
          ) : null}
          {money ? (
            <>
              <label className="sr-only" htmlFor="f-due">Pending</label>
              <Select id="f-due" value={due} onChange={(e) => setDue(e.target.value)}>
                <option value="">Pending or not</option>
                <option value="receivable">To receive from them</option>
                <option value="payable">To pay them</option>
              </Select>
            </>
          ) : null}
          <label className="check"><input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> Archived</label>
        </div>
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.parties.length === 0 ? (
        <EmptyState icon="parties" title={dq || role || group || territory || due ? "No party matches" : "No parties yet"}>
          {!dq && s.scope("parties", "view") === "own" ? <p>Parties you look after appear here once your Owner or Accountant puts you in charge of them.</p> : null}
          {!dq && s.scope("parties", "view") === "workspace" ? <p>Connect Tally to bring in your customers and suppliers, or add a party yourself.</p> : null}
        </EmptyState>
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Party</th><th>Role</th><th className="hide-sm">Phone</th><th className="hide-sm">In charge</th>
                  {money ? <><th className="num-col">To receive</th><th className="num-col hide-sm">To pay</th></> : null}
                </tr>
              </thead>
              <tbody>
                {list.data.parties.map((p) => (
                  <tr key={p.id} className="row-link" tabIndex={0} onClick={() => s.openParty(p.id)} onKeyDown={(e) => e.key === "Enter" && s.openParty(p.id)}>
                    <td>
                      <div className="cell-main">{p.name}</div>
                      <div className="cell-sub">
                        {p.code ? <span className="mono">{p.code} · </span> : null}
                        {p.tally.linked ? (p.tally.group ?? "Tally") : "Not in Tally yet"}
                        {p.group ? ` · ${p.group.name}` : ""}{p.territory ? ` · ${p.territory.name}` : ""}
                      </div>
                    </td>
                    <td>{p.roles.map((r) => ROLE_LABEL[r] ?? r).join(", ")}</td>
                    <td className="hide-sm">{p.phone ?? "—"}</td>
                    <td className="hide-sm">{p.collector?.name ?? p.salesperson?.name ?? "—"}</td>
                    {money ? (
                      <>
                        <td className="num num-col">{p.receivable_paise ? rupees(p.receivable_paise) : "—"}</td>
                        <td className="num num-col hide-sm">{p.payable_paise ? rupees(p.payable_paise) : "—"}</td>
                      </>
                    ) : null}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={list.data.total} onChange={setOffset} />
        </>
      )}
      <PartyDialog open={creating} lists={lists.data} onClose={() => setCreating(false)} onSaved={(p) => { setCreating(false); s.openParty(p.id); }} />
      <ListsDialog open={managing} lists={lists.data} onClose={() => setManaging(false)} onChanged={() => void lists.reload()} />
    </div>
  );
}

// ---------- one party ----------

type Tab = "summary" | "bills" | "ledger" | "follow" | "activity" | "products" | "prices" | "orders" | "schemes" | "visits" | "files";

function PartyPage({ id, onBack }: { id: string; onBack: () => void }) {
  const s = useSession();
  const p = useLoad<PartyDetail>(s.ws(`/parties/${id}`));
  const lists = useLoad<Lists>(s.ws("/party-lists"));
  const [tab, setTab] = useState<Tab>("summary");
  const [editing, setEditing] = useState(false);
  const [follow, setFollow] = useState<FollowUp["kind"] | null>(null);
  const [receiving, setReceiving] = useState(false);
  const [viewing, setViewing] = useState<string | null>(null);
  const [sharing, setSharing] = useState(false);
  const money = s.can("receivables");
  const canFollow = s.can("receivables", "create") || s.can("parties", "edit");
  const bills = useLoad<{ bills: BillRow[] }>(money ? s.ws(`/parties/${id}/bills`) : null);

  if (p.error) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onBack}>All parties</Button></div>
        <Banner tone="danger" title="Could not open this party">{p.error}</Banner>
      </div>
    );
  }
  if (!p.data) return <Loading label="Opening party" />;
  const d = p.data;
  const tabs: { id: Tab; label: string }[] = [
    { id: "summary", label: "Summary" },
    ...(money && d.tally.linked ? [{ id: "bills" as Tab, label: "Outstanding" }, { id: "ledger" as Tab, label: "Ledger" }] : []),
    ...(s.can("inventory") && d.tally.linked ? [{ id: "products" as Tab, label: "Products" }] : []),
    ...(s.can("sales") ? [{ id: "orders" as Tab, label: "Orders" }] : []),
    ...(s.can("prices") ? [{ id: "prices" as Tab, label: "Prices" }, { id: "schemes" as Tab, label: "Schemes" }] : []),
    { id: "follow", label: "Follow-ups" },
    ...(s.can("routes") ? [{ id: "visits" as Tab, label: "Visits" }] : []),
    ...(s.can("attachments") ? [{ id: "files" as Tab, label: "Files" }] : []),
    { id: "activity", label: "Activity" },
  ];
  const tel = d.phone?.replace(/[^\d+]/g, "");
  const wa = d.phone ? d.phone.replace(/\D/g, "").replace(/^0+/, "") : "";
  return (
    <div className="page">
      <div><Button icon="back" variant="ghost" onClick={onBack}>All parties</Button></div>
      <PageHeader
        title={d.name}
        subtitle={[d.code, d.roles.map((r) => ROLE_LABEL[r] ?? r).join(", "), d.tally.linked ? `Tally: ${d.tally.group ?? "ledger"}` : "Not in Tally yet"].filter(Boolean).join(" · ")}
        actions={
          <>
            {tel ? <a className="btn btn-secondary btn-md" href={`tel:${tel}`}><Icon name="phone" /> <span>Call</span></a> : null}
            {wa ? <a className="btn btn-secondary btn-md" href={`https://wa.me/${wa.length === 10 ? `91${wa}` : wa}`} target="_blank" rel="noreferrer"><Icon name="whatsapp" /> <span>WhatsApp</span></a> : null}
            {s.can("receivables", "create") ? <Button variant="primary" icon="receipt" onClick={() => setReceiving(true)}>Receive payment</Button> : null}
            {money && d.tally.linked ? <Button icon="share" onClick={() => setSharing(true)}>Share balance</Button> : null}
            {canFollow ? <Button icon="follow-up" onClick={() => setFollow("call")}>Add follow-up</Button> : null}
            {s.can("parties", "edit") ? <Button icon="edit" onClick={() => setEditing(true)}>Edit</Button> : null}
            <LedgerPushButton d={d} onDone={() => void p.reload()} />
          </>
        }
      />
      {d.archived ? <Banner tone="warning">This party is archived. Its history stays.</Banner> : null}
      {d.ledger_waiting && !d.tally.linked ? (
        <Banner tone="info" title="Ledger waiting for Push to Tally">
          Someone asked for this party's ledger to be created in Tally. It goes when the Owner or an Accountant presses Push ledger to Tally.
        </Banner>
      ) : null}
      {d.tally.linked && !d.tally.found ? <Banner tone="warning">This party's Tally ledger is not in the copy any more (it may have been deleted in Tally).</Banner> : null}
      {d.tally.deleted_in_tally ? <Banner tone="warning">This party's ledger was deleted in Tally. Vahikosha keeps it for history.</Banner> : null}
      {money && d.receivable ? (
        <div className="grid-cards">
          <Card><div className="stat"><span className="stat-head"><Icon name="receivables" size={16} /> To receive</span><span className="stat-value num">{inr(d.receivable.total_paise)}</span>{d.receivable.overdue_paise ? <span className="cell-sub">Overdue {inr(d.receivable.overdue_paise)}</span> : <span className="cell-sub">Nothing overdue</span>}{d.received_not_in_tally_paise ? <span className="cell-sub">{inr(d.received_not_in_tally_paise)} received in Vahikosha, not in Tally yet</span> : null}</div></Card>
          {d.payable && d.payable.total_paise ? <Card><div className="stat"><span className="stat-head"><Icon name="wallet" size={16} /> To pay</span><span className="stat-value num">{inr(d.payable.total_paise)}</span></div></Card> : null}
          <Card><div className="stat"><span className="stat-head"><Icon name="promise" size={16} /> Open promises</span><span className="stat-value">{d.open.promises}</span>{d.open.disputes ? <span className="cell-sub">{d.open.disputes} open dispute{d.open.disputes > 1 ? "s" : ""}</span> : null}</div></Card>
          {d.tally.closing_paise != null ? <Card><div className="stat"><span className="stat-head"><Icon name="tally" size={16} /> Tally balance</span><span className="stat-value num">{drCr(d.tally.closing_paise)}</span></div></Card> : null}
        </div>
      ) : null}
      <Tabs tabs={tabs} value={tab} onChange={setTab} label="Party" />
      {tab === "summary" ? <Summary d={d} reload={() => void p.reload()} /> : null}
      {tab === "bills" ? <Bills rows={bills.data?.bills ?? null} error={bills.error} receivable={d.receivable} /> : null}
      {tab === "ledger" ? <LedgerTab id={id} /> : null}
      {tab === "products" ? <PartyProductsTab partyId={id} /> : null}
      {tab === "prices" ? <PartyPricingCard partyId={id} /> : null}
      {tab === "orders" ? <PartyOrders partyId={id} /> : null}
      {tab === "schemes" ? <PartySchemes partyId={id} partyName={d.name} group={d.group} /> : null}
      {tab === "follow" ? <PartyFollowUps id={id} onAdd={canFollow ? (k) => setFollow(k) : undefined} /> : null}
      {tab === "activity" ? <Activity id={id} /> : null}
      {tab === "visits" ? <PartyVisits partyId={id} /> : null}
      {tab === "files" ? <Attachments frame="card" kind="party" targetId={id} emptyText="No files yet. Keep the party's papers here: GST certificate, cheque leaf, signed agreement, shop photo." /> : null}
      <EntryDialog open={receiving} kind="receipt" party={{ id: d.id, name: d.name }} onClose={() => setReceiving(false)} onSaved={(e) => { void p.reload(); void bills.reload(); setViewing(e.id); }} />
      {sharing ? <ShareBalanceDialog partyId={d.id} open onClose={() => setSharing(false)} /> : null}
      <EntryView id={viewing} onClose={() => setViewing(null)} onChanged={() => { void p.reload(); void bills.reload(); }} />
      <PartyDialog open={editing} party={d} lists={lists.data} onClose={() => setEditing(false)} onSaved={() => { setEditing(false); void p.reload(); }} />
      {follow ? (
        <FollowUpDialog
          open
          party={{ id: d.id, name: d.name }}
          kind={follow}
          bills={bills.data?.bills.filter((b) => b.side === "receivable").map((b) => b.bill)}
          onClose={() => setFollow(null)}
          onSaved={() => { void p.reload(); setTab("follow"); }}
        />
      ) : null}
    </div>
  );
}

function Summary({ d, reload }: { d: PartyDetail; reload: () => void }) {
  const s = useSession();
  const [contact, setContact] = useState<Contact | "new" | null>(null);
  return (
    <div className="two-col">
      <Card title="Details">
        <dl className="kv">
          <dt>Party code</dt>
          <dd>
            <span className="mono">{d.code ?? "—"}</span>{" "}
            {d.code ? (d.code === d.code_in_tally ? <Badge tone="success">In Tally</Badge> : <Badge tone="warning">Not in Tally yet</Badge>) : null}
          </dd>
          {d.route_code || d.city ? <><dt>Route · City</dt><dd>{[d.route_code, d.city].filter(Boolean).join(" · ")}</dd></> : null}
          <dt>GSTIN</dt><dd className="mono">{d.gstin ?? "—"}</dd>
          {d.pan ? <><dt>PAN</dt><dd className="mono">{d.pan}</dd></> : null}
          <dt>Phone</dt><dd>{d.phone ?? "—"}</dd>
          <dt>Email</dt><dd>{d.email ?? "—"}</dd>
          <dt>Address</dt><dd style={{ whiteSpace: "pre-line" }}>{[d.address, d.state, d.pincode].filter(Boolean).join("\n") || "—"}</dd>
          <dt>Credit</dt><dd>{d.tally.credit_period ?? (d.credit_days != null ? `${d.credit_days} days` : "—")}{d.credit_limit_paise != null ? ` · limit ${inr(d.credit_limit_paise)}` : ""}</dd>
          <dt>Group</dt><dd>{d.group?.name ?? "—"}</dd>
          <dt>Territory</dt><dd>{d.territory?.name ?? "—"}</dd>
          <dt>Salesperson</dt><dd>{d.salesperson?.name ?? "—"}</dd>
          <dt>Collector</dt><dd>{d.collector?.name ?? "—"}</dd>
          {d.notes ? <><dt>Notes</dt><dd style={{ whiteSpace: "pre-line" }}>{d.notes}</dd></> : null}
        </dl>
        {d.tally.linked ? <p className="cell-sub" style={{ marginTop: 12 }}>Name, GSTIN, address and phone come from Tally. Change them in Tally and they follow here after the next sync.</p> : null}
        {!d.tally.linked ? <p className="cell-sub" style={{ marginTop: 12 }}>This party is not in Tally yet. Its ledger is created under {d.tally.parent_for_new ?? "Sundry Debtors"}{d.code ? `, with ${d.code} as its alias,` : ""} when the Owner or an Accountant presses Push ledger to Tally, or pushes one of its entries.</p> : null}
        {d.tally.linked && d.code && d.code !== d.code_in_tally ? <p className="cell-sub" style={{ marginTop: 12 }}>The code {d.code} goes to Tally as this ledger's alias when the Owner or an Accountant presses Write code to Tally.{d.code_in_tally ? ` Tally now has ${d.code_in_tally}.` : ""}</p> : null}
      </Card>
      <Card title="Contacts" actions={s.can("parties", "edit") ? <Button size="sm" icon="add" onClick={() => setContact("new")}>Add contact</Button> : null}>
        {d.contacts.length === 0 ? <p className="muted">No contacts yet. Add the people you call at this party.</p> : (
          <ul className="contact-list">
            {d.contacts.map((c) => (
              <li key={c.id}>
                <div>
                  <div className="cell-main">{c.name} {c.is_primary ? <Badge tone="info">Main</Badge> : null}</div>
                  <div className="cell-sub">{[c.designation, c.mobile ?? c.phone, c.email].filter(Boolean).join(" · ")}</div>
                </div>
                <div className="fu-actions">
                  {c.mobile || c.phone ? <a className="btn btn-ghost btn-sm" href={`tel:${(c.mobile ?? c.phone ?? "").replace(/[^\d+]/g, "")}`}>Call</a> : null}
                  {s.can("parties", "edit") ? <Button size="sm" variant="ghost" onClick={() => setContact(c)}>Edit</Button> : null}
                </div>
              </li>
            ))}
          </ul>
        )}
      </Card>
      <ContactDialog partyId={d.id} contact={contact} onClose={() => setContact(null)} onSaved={reload} />
    </div>
  );
}

function Bills({ rows, error, receivable }: { rows: BillRow[] | null; error: string | null; receivable?: Ageing }) {
  if (error) return <Banner tone="danger">{error}</Banner>;
  if (!rows) return <Loading />;
  if (!rows.length) return <EmptyState icon="receivables" title="Nothing pending">All bills of this party are settled in Tally.</EmptyState>;
  return (
    <div className="form">
      {receivable && receivable.total_paise ? <Card title="To receive, by age of bill"><AgeingBars a={receivable} /></Card> : null}
      <div className="table-wrap">
        <table className="table">
          <thead><tr><th>Bill</th><th>Side</th><th>Bill date</th><th>Due</th><th className="num-col">Pending</th></tr></thead>
          <tbody>
            {rows.map((b) => (
              <tr key={`${b.side}|${b.bill}`}>
                <td className="mono">{b.bill || "On account"} {b.disputed ? <Badge tone="warning">Disputed</Badge> : null} {b.received_not_in_tally_paise ? <Badge tone="info">{inr(b.received_not_in_tally_paise)} received in Vahikosha</Badge> : null}</td>
                <td>{b.side === "receivable" ? "To receive" : "To pay"}</td>
                <td className="num">{dmy(b.bill_date)}</td>
                <td className="num">{dmy(b.due_date)} {b.overdue_days ? <Badge tone="danger">{b.overdue_days} days overdue</Badge> : null}</td>
                <td className="num num-col">{rupees(b.pending_paise)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

type LedgerLine = { guid: string; date: string; voucher_type: string; number: string | null; narration: string | null; amount_paise: number; balance_paise: number };

function LedgerTab({ id }: { id: string }) {
  const s = useSession();
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const qs = new URLSearchParams();
  if (from) qs.set("from", from);
  if (to) qs.set("to", to);
  const l = useLoad<{ opening_paise: number; closing_paise: number; lines: LedgerLine[] }>(s.ws(`/parties/${id}/ledger?${qs}`));
  const fresh = useLoad<{ freshness: Freshness }>(s.can("tally") ? s.ws("/tally") : null);
  return (
    <div className="form">
      <div className="toolbar">
        <div className="filters">
          <label className="sr-only" htmlFor="l-from">From date</label>
          <input id="l-from" type="date" className="input" value={from} onChange={(e) => setFrom(e.target.value)} style={{ width: 160 }} />
          <label className="sr-only" htmlFor="l-to">To date</label>
          <input id="l-to" type="date" className="input" value={to} onChange={(e) => setTo(e.target.value)} style={{ width: 160 }} />
        </div>
        {fresh.data ? <FreshnessBadge f={fresh.data.freshness} /> : null}
      </div>
      {l.error ? <Banner tone="danger">{l.error}</Banner> : !l.data ? <Loading /> : (
        <div className="table-wrap">
          <table className="table">
            <thead><tr><th>Date</th><th>Voucher</th><th className="hide-sm">Narration</th><th className="num-col">Debit</th><th className="num-col">Credit</th><th className="num-col">Balance</th></tr></thead>
            <tbody>
              <tr><td colSpan={3} className="cell-main">Opening balance</td><td /><td /><td className="num num-col">{drCr(l.data.opening_paise)}</td></tr>
              {l.data.lines.map((x) => (
                <tr key={x.guid}>
                  <td className="num">{dmy(x.date)}</td>
                  <td>{x.voucher_type} <span className="mono">{x.number ?? ""}</span></td>
                  <td className="hide-sm cell-sub">{x.narration ?? ""}</td>
                  <td className="num num-col">{x.amount_paise < 0 ? rupees(-x.amount_paise) : ""}</td>
                  <td className="num num-col">{x.amount_paise > 0 ? rupees(x.amount_paise) : ""}</td>
                  <td className="num num-col">{drCr(x.balance_paise)}</td>
                </tr>
              ))}
              <tr><td colSpan={3} className="cell-main">Closing balance</td><td /><td /><td className="num num-col cell-main">{drCr(l.data.closing_paise)}</td></tr>
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

function PartyFollowUps({ id, onAdd }: { id: string; onAdd?: (k: FollowUp["kind"]) => void }) {
  const s = useSession();
  const list = useLoad<{ follow_ups: FollowUp[] }>(s.ws(`/follow-ups?party_id=${id}&view=all`));
  const [closing, setClosing] = useState<FollowUp | null>(null);
  return (
    <div className="form">
      {onAdd ? (
        <div className="filters">
          <Button size="sm" icon="phone" onClick={() => onAdd("call")}>Call or visit note</Button>
          <Button size="sm" icon="promise" onClick={() => onAdd("promise")}>Promise to pay</Button>
          <Button size="sm" icon="complaint" onClick={() => onAdd("dispute")}>Dispute</Button>
          <Button size="sm" icon="party-ledger" onClick={() => onAdd("balance_confirmation")}>Balance confirmation</Button>
        </div>
      ) : null}
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.follow_ups.length === 0 ? (
        <EmptyState icon="follow-up" title="No follow-ups yet">Notes from calls and visits, promises to pay and disputes appear here.</EmptyState>
      ) : (
        <ul className="fu-list">
          {list.data.follow_ups.map((f) => <FollowUpRow key={f.id} f={f} showParty={false} onClose={onAdd ? setClosing : undefined} />)}
        </ul>
      )}
      <CloseFollowUpDialog f={closing} onClose={() => setClosing(null)} onSaved={() => void list.reload()} />
    </div>
  );
}

type ActivityItem =
  | { type: "follow_up"; id: string; kind: FollowUp["kind"]; note: string | null; status: string; at: number; by: string; promise_paise: number | null; promise_date: string | null; bill: string | null }
  | { type: "tally_voucher"; guid: string; date: string; voucher_type: string; number: string | null; amount_paise: number };

function Activity({ id }: { id: string }) {
  const s = useSession();
  const a = useLoad<{ items: ActivityItem[] }>(s.ws(`/parties/${id}/activity`));
  if (a.error) return <Banner tone="danger">{a.error}</Banner>;
  if (!a.data) return <Loading />;
  if (!a.data.items.length) return <EmptyState icon="audit-log" title="Nothing yet" />;
  return (
    <ol className="timeline">
      {a.data.items.map((it) =>
        it.type === "tally_voucher" ? (
          <li key={it.guid}>
            <span className="timeline-icon"><Icon name="tally" size={16} /></span>
            <div>
              <div className="cell-main">{it.voucher_type} <span className="mono">{it.number ?? ""}</span> <span className="num">{drCr(it.amount_paise)}</span></div>
              <div className="cell-sub">In Tally · {dmy(it.date)}</div>
            </div>
          </li>
        ) : (
          <li key={it.id}>
            <span className="timeline-icon"><Icon name={it.kind === "promise" ? "promise" : it.kind === "dispute" ? "complaint" : it.kind === "visit" ? "visit" : "note"} size={16} /></span>
            <div>
              <div className="cell-main">
                {it.kind === "promise" ? `Promised ${inr(it.promise_paise ?? 0)} by ${dmy(it.promise_date)}` : it.kind === "dispute" ? `Dispute${it.bill ? ` on ${it.bill}` : ""}` : it.kind === "balance_confirmation" ? "Balance confirmation" : it.kind === "visit" ? "Visit" : it.kind === "call" ? "Call" : "Note"}
              </div>
              {it.note ? <div>{it.note}</div> : null}
              <div className="cell-sub">{it.by} · {new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(it.at)}</div>
            </div>
          </li>
        ),
      )}
    </ol>
  );
}

type PushPreview = {
  what: { name: string; alias: string | null; parent: string; gstin: string | null; mobile: string | null; state: string | null };
  companies: { id: string; name: string; here: boolean; state: "create" | "code" | "copy" | "nothing" | "unavailable"; note: string | null; tally_company: string | null }[];
};

const PUSH_STATE: Record<PushPreview["companies"][number]["state"], string> = {
  create: "New ledger", code: "Code written as alias", copy: "Party made here, then new ledger", nothing: "Nothing to send", unavailable: "Cannot send",
};

/** Push to Tally on one party, for the Owner or an Accountant. It always opens a confirm window
 *  first: which Tally company (or companies) it goes to and exactly what is written. Nothing is
 *  sent until "Send to Tally" is pressed. */
function LedgerPushButton({ d, onDone }: { d: PartyDetail; onDone: () => void }) {
  const s = useSession();
  const [open, setOpen] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  if (!s.can("tally", "approve") || d.archived) return null;
  const create = !d.tally.linked;
  const here = create || (!!d.code && d.code !== d.code_in_tally);
  if (!here && s.sameOrg.length < 2) return null;
  return (
    <>
      <Button icon="tally" onClick={() => (setMsg(null), setOpen(true))}>{create ? "Push ledger to Tally" : here ? "Write code to Tally" : "Push to Tally"}</Button>
      {msg ? <span className="cell-sub" role="status">{msg}</span> : null}
      <LedgerPushDialog open={open} party={d} onClose={() => setOpen(false)} onSent={(m) => (setOpen(false), setMsg(m), onDone())} />
    </>
  );
}

export function LedgerPushDialog({ open, party, onClose, onSent }: { open: boolean; party: { id: string; name: string }; onClose: () => void; onSent: (msg: string) => void }) {
  const s = useSession();
  const pv = useLoad<PushPreview>(open ? s.ws(`/parties/${party.id}/push-ledger`) : null);
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const can = (st: string) => st === "create" || st === "code" || st === "copy";
  useEffect(() => {
    if (!open) return;
    setError(null);
    // The business you are in is ticked first, when there is something to send there.
    const me = pv.data?.companies.find((c) => c.here);
    setPicked(me && can(me.state) ? [me.id] : []);
  }, [open, pv.data]);
  const p = pv.data;
  const exists = p?.companies.filter((c) => picked.includes(c.id) && c.state === "code") ?? [];
  async function send() {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/parties/${party.id}/push-ledger`), { companies: picked });
      const names = p!.companies.filter((c) => picked.includes(c.id)).map((c) => c.tally_company ?? c.name);
      onSent(`Queued for Tally: ${names.join(", ")}.`);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={open} title={`Push ${party.name} to Tally?`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" icon="tally" busy={busy} disabled={!picked.length} onClick={() => void send()}>Send to Tally</Button></>}>
      {pv.error ? <Banner tone="danger">{pv.error}</Banner> : !p ? <Loading /> : (
        <div className="form">
          {error ? <Banner tone="danger">{error}</Banner> : null}
          <div>
            <h3 className="card-title">What is written in Tally</h3>
            <dl className="kv">
              <dt>Ledger name</dt><dd>{p.what.name}</dd>
              <dt>Alias (party code)</dt><dd className="mono">{p.what.alias ?? <span className="muted">None</span>}</dd>
              <dt>Group</dt><dd>{p.what.parent}</dd>
              <dt>GSTIN</dt><dd className="mono">{p.what.gstin ?? <span className="muted">None</span>}</dd>
              <dt>Mobile</dt><dd className="num">{p.what.mobile ?? <span className="muted">None</span>}</dd>
            </dl>
          </div>
          <fieldset className="field">
            <legend className="field-label">Send to which Tally company</legend>
            <div className="stack-sm">
              {p.companies.map((c) => (
                <label key={c.id} className="check" style={{ alignItems: "flex-start" }}>
                  <input type="checkbox" disabled={!can(c.state)} checked={picked.includes(c.id)}
                    onChange={(e) => setPicked((x) => (e.target.checked ? [...x, c.id] : x.filter((y) => y !== c.id)))} />
                  <span>
                    {c.tally_company ?? c.name}{c.here ? " (this business)" : ""} <Badge tone={can(c.state) ? "info" : "neutral"}>{PUSH_STATE[c.state]}</Badge>
                    {c.note ? <span className="cell-sub" style={{ display: "block" }}>{c.note}</span> : null}
                  </span>
                </label>
              ))}
            </div>
          </fieldset>
          {exists.length ? (
            <Banner tone="warning" title="Ledger already in Tally">
              {exists.map((c) => c.tally_company ?? c.name).join(", ")} already {exists.length > 1 ? "have" : "has"} this ledger. Only the party code is written as its alias; aliases typed in Tally stay.
            </Banner>
          ) : null}
          <p className="field-hint">Nothing goes to Tally until you press Send to Tally. Each company's Tally PC sends it when it is online.</p>
        </div>
      )}
    </Dialog>
  );
}

// ---------- dialogs ----------

function PartyDialog({ open, party, lists, onClose, onSaved }: { open: boolean; party?: PartyDetail; lists: Lists | null; onClose: () => void; onSaved: (p: Party) => void }) {
  const s = useSession();
  const formId = useId();
  const linked = party?.tally.linked ?? false;
  const full = s.scope("parties", "edit") === "workspace" || !party;
  const [f, setF] = useState(() => init(party));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // New party: the companies to make it in (none ticked at first) and "Create ledger in Tally".
  const many = !party && s.sameOrg.length > 1;
  const [companies, setCompanies] = useState<string[]>([]);
  const [ledger, setLedger] = useState(false);
  const [making, setMaking] = useState(false);
  useEffect(() => {
    if (open) {
      setF(init(party));
      setError(null);
      setCompanies([]);
      setLedger(false);
    }
  }, [open, party]);
  async function makeCode() {
    setMaking(true);
    try {
      const q = new URLSearchParams({ route: f.route_code, city: f.city });
      const out = await bridge.api<{ code: string }>("GET", s.ws(`/party-code?${q}`));
      setF((x) => ({ ...x, code: out.code }));
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setMaking(false);
    }
  }
  const set = (k: keyof ReturnType<typeof init>) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    if (!f.roles.length) return setError("Choose at least one role.");
    if (many && !companies.length) return setError("Tick at least one company to make this party in.");
    const limit = f.credit_limit.trim() ? toPaise(f.credit_limit) : null;
    if (f.credit_limit.trim() && limit == null) return setError("Credit limit is not a valid amount.");
    const body: Record<string, unknown> = {
      roles: f.roles, notes: f.notes, credit_days: f.credit_days.trim() ? Number(f.credit_days) : null, credit_limit_paise: limit,
      group_id: f.group_id || null, territory_id: f.territory_id || null, pan: f.pan,
      code: f.code, route_code: f.route_code, city: f.city,
    };
    if (full && s.scope("parties", "edit") === "workspace") {
      body.salesperson_id = f.salesperson_id || null;
      body.collector_id = f.collector_id || null;
    }
    if (!linked) Object.assign(body, { name: f.name, gstin: f.gstin, phone: f.phone, email: f.email, address: f.address, state: f.state, pincode: f.pincode, tally_parent: f.tally_parent });
    if (party) body.version = party.version;
    setBusy(true);
    try {
      if (party) {
        onSaved(await bridge.api<Party>("PATCH", s.ws(`/parties/${party.id}`), body));
      } else {
        type Made = { company: { id: string; name: string }; id: string; ledger: "queued" | "waiting" | "not_asked" };
        const out = await bridge.api<{ parties: Made[] }>("POST", s.ws("/parties/in-companies"), {
          party: body, companies: many ? companies : [s.workspaceId], create_ledger: ledger,
        });
        const here = out.parties.find((m) => m.company.id === s.workspaceId) ?? null;
        const first = out.parties[0];
        if (here) onSaved({ id: here.id } as Party);
        else if (first) s.openCompany(first.company.id, "parties", { party: first.id });
      }
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open={open} size="lg" title={party ? `Edit ${party.name}` : "New party"} onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>{party ? "Save" : "Add party"}</Button></>}>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        {linked ? <Banner tone="info">Name, GSTIN, address and phone come from Tally. Change them in Tally.</Banner> : null}
        {!linked ? (
          <>
            <Field label="Party name" required hint={party ? undefined : "Use the name you want as its Tally ledger. It goes to Tally only on a Push to Tally press, or when you tick Create its ledger in Tally below."}>
              {(p) => <TextInput {...p} value={f.name} maxLength={200} onChange={set("name")} autoFocus />}
            </Field>
            <div className="form-row">
              <Field label="GSTIN">{(p) => <TextInput {...p} className="input mono" value={f.gstin} maxLength={15} onChange={set("gstin")} />}</Field>
              <Field label="Phone">{(p) => <TextInput {...p} type="tel" value={f.phone} maxLength={20} onChange={set("phone")} />}</Field>
              <Field label="Email">{(p) => <TextInput {...p} type="email" value={f.email} onChange={set("email")} />}</Field>
            </div>
            <Field label="Address">{(p) => <textarea {...p} className="input textarea" rows={2} value={f.address} maxLength={500} onChange={set("address")} />}</Field>
            <div className="form-row">
              <Field label="State">{(p) => <TextInput {...p} value={f.state} onChange={set("state")} />}</Field>
              <Field label="PIN code">{(p) => <TextInput {...p} inputMode="numeric" value={f.pincode} maxLength={6} onChange={set("pincode")} />}</Field>
              <Field label="Tally group for its ledger">
                {(p) => (
                  <Select {...p} value={f.tally_parent} onChange={set("tally_parent")}>
                    <option value="Sundry Debtors">Sundry Debtors (customers)</option>
                    <option value="Sundry Creditors">Sundry Creditors (suppliers)</option>
                  </Select>
                )}
              </Field>
            </div>
          </>
        ) : null}
        <div className="form-row">
          <Field label="Route code" hint="For example R1.">
            {(p) => <TextInput {...p} className="input mono" value={f.route_code} maxLength={10} onChange={(e) => setF((x) => ({ ...x, route_code: e.target.value.toUpperCase() }))} />}
          </Field>
          <Field label="City">{(p) => <TextInput {...p} value={f.city} maxLength={60} onChange={set("city")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="Party code" hint={linked ? "Goes to Tally as the ledger's alias when the Owner or an Accountant presses Write code to Tally." : "Goes to Tally as the ledger's alias. No two parties share a code."}>
            {(p) => (
              <div className="input-and-button">
                <TextInput {...p} className="input mono" value={f.code} maxLength={30} onChange={(e) => setF((x) => ({ ...x, code: e.target.value.toUpperCase() }))} placeholder="R1-MYSURU-001" />
                <Button onClick={() => void makeCode()} busy={making} disabled={!f.route_code.trim() && !f.city.trim()}>Make code</Button>
              </div>
            )}
          </Field>
        </div>
        {!party ? (
          <fieldset className="fieldset">
            {many ? (
              <>
                <legend className="field-label">Make this party in</legend>
                <div className="filters">
                  {s.sameOrg.map((w) => (
                    <label key={w.id} className="check">
                      <input type="checkbox" checked={companies.includes(w.id)} onChange={(e) => setCompanies((c) => (e.target.checked ? [...c, w.id] : c.filter((x) => x !== w.id)))} /> {w.name}
                    </label>
                  ))}
                </div>
                <p className="field-hint">Tick each company that deals with this party. The copies are linked as one party in All companies. Party group, territory and people are set only in {s.workspace.name}.</p>
              </>
            ) : null}
            <label className="check">
              <input type="checkbox" checked={ledger} onChange={(e) => setLedger(e.target.checked)} />
              <span>
                Create its ledger in Tally{many ? " in each ticked company" : ""}
                <span className="field-hint" style={{ display: "block" }}>
                  {s.can("tally", "approve")
                    ? "Ticking this is your Push to Tally press: the ledger goes to Tally with the party code as its alias."
                    : "The ledger waits until the Owner or an Accountant presses Push ledger to Tally."}
                </span>
              </span>
            </label>
          </fieldset>
        ) : null}
        <fieldset className="fieldset">
          <legend className="field-label">Roles</legend>
          <div className="filters">
            {Object.entries(ROLE_LABEL).map(([k, v]) => (
              <label key={k} className="check">
                <input type="checkbox" checked={f.roles.includes(k)} onChange={(e) => setF((x) => ({ ...x, roles: e.target.checked ? [...x.roles, k] : x.roles.filter((r) => r !== k) }))} /> {v}
              </label>
            ))}
          </div>
        </fieldset>
        <div className="form-row">
          <Field label="Party group">
            {(p) => (
              <Select {...p} value={f.group_id} onChange={set("group_id")}>
                <option value="">None</option>
                {lists?.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </Select>
            )}
          </Field>
          <Field label="Territory">
            {(p) => (
              <Select {...p} value={f.territory_id} onChange={set("territory_id")}>
                <option value="">None</option>
                {lists?.territories.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
              </Select>
            )}
          </Field>
          <Field label="PAN">{(p) => <TextInput {...p} className="input mono" value={f.pan} maxLength={10} onChange={set("pan")} />}</Field>
        </div>
        {s.scope("parties", "edit") === "workspace" ? (
          <div className="form-row">
            <Field label="Salesperson">
              {(p) => (
                <Select {...p} value={f.salesperson_id} onChange={set("salesperson_id")}>
                  <option value="">None</option>
                  {lists?.people.map((u) => <option key={u.id} value={u.id}>{u.name} ({u.role})</option>)}
                </Select>
              )}
            </Field>
            <Field label="Collector" hint="Sees this party on their phone and collects from it.">
              {(p) => (
                <Select {...p} value={f.collector_id} onChange={set("collector_id")}>
                  <option value="">None</option>
                  {lists?.people.map((u) => <option key={u.id} value={u.id}>{u.name} ({u.role})</option>)}
                </Select>
              )}
            </Field>
          </div>
        ) : null}
        <div className="form-row">
          <Field label="Credit days" hint={linked && party?.tally.credit_period ? `Tally's bills carry ${party.tally.credit_period}; that wins.` : "Used for due dates when a bill has no credit period."}>
            {(p) => <TextInput {...p} inputMode="numeric" value={f.credit_days} onChange={set("credit_days")} />}
          </Field>
          <Field label="Credit limit (₹)">{(p) => <TextInput {...p} inputMode="decimal" value={f.credit_limit} onChange={set("credit_limit")} />}</Field>
        </div>
        <Field label="Notes">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} value={f.notes} onChange={set("notes")} />}</Field>
      </form>
    </Dialog>
  );
}

function init(p?: PartyDetail) {
  return {
    name: p?.name ?? "", gstin: p?.gstin ?? "", phone: p?.phone ?? "", email: p?.email ?? "", address: p?.address ?? "",
    state: p?.state ?? "", pincode: p?.pincode ?? "", tally_parent: p?.tally.parent_for_new ?? "Sundry Debtors", pan: p?.pan ?? "",
    roles: p?.roles ?? ["customer"], group_id: p?.group?.id ?? "", territory_id: p?.territory?.id ?? "",
    salesperson_id: p?.salesperson?.id ?? "", collector_id: p?.collector?.id ?? "", notes: p?.notes ?? "",
    credit_days: p?.credit_days != null ? String(p.credit_days) : "",
    credit_limit: p?.credit_limit_paise != null ? String(p.credit_limit_paise / 100) : "",
    code: p?.code ?? "", route_code: p?.route_code ?? "", city: p?.city ?? "",
  };
}

function ContactDialog({ partyId, contact, onClose, onSaved }: { partyId: string; contact: Contact | "new" | null; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const formId = useId();
  const c = contact && contact !== "new" ? contact : null;
  const [f, setF] = useState({ name: "", designation: "", mobile: "", email: "", is_primary: false });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    setF({ name: c?.name ?? "", designation: c?.designation ?? "", mobile: c?.mobile ?? c?.phone ?? "", email: c?.email ?? "", is_primary: c?.is_primary ?? false });
    setError(null);
  }, [contact]); // eslint-disable-line react-hooks/exhaustive-deps

  async function save(body: Record<string, unknown>) {
    setBusy(true);
    setError(null);
    try {
      await bridge.api(c ? "PATCH" : "POST", s.ws(c ? `/parties/${partyId}/contacts/${c.id}` : `/parties/${partyId}/contacts`), body);
      onSaved();
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open={!!contact} size="sm" title={c ? `Edit ${c.name}` : "Add contact"} onClose={onClose}
      footer={<>{c ? <Button variant="danger" onClick={() => save({ archived: true })} busy={busy}>Remove</Button> : null}<span style={{ flex: 1 }} /><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>Save</Button></>}>
      <form id={formId} className="form" onSubmit={(e) => { e.preventDefault(); void save({ ...f, mobile: f.mobile || null, email: f.email || null, designation: f.designation || null }); }}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Name" required>{(p) => <TextInput {...p} value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} autoFocus />}</Field>
        <Field label="Designation">{(p) => <TextInput {...p} value={f.designation} onChange={(e) => setF({ ...f, designation: e.target.value })} />}</Field>
        <Field label="Mobile">{(p) => <TextInput {...p} type="tel" value={f.mobile} onChange={(e) => setF({ ...f, mobile: e.target.value })} />}</Field>
        <Field label="Email">{(p) => <TextInput {...p} type="email" value={f.email} onChange={(e) => setF({ ...f, email: e.target.value })} />}</Field>
        <label className="check"><input type="checkbox" checked={f.is_primary} onChange={(e) => setF({ ...f, is_primary: e.target.checked })} /> Main contact</label>
      </form>
    </Dialog>
  );
}

function ListsDialog({ open, lists, onClose, onChanged }: { open: boolean; lists: Lists | null; onClose: () => void; onChanged: () => void }) {
  const s = useSession();
  const [group, setGroup] = useState("");
  const [terr, setTerr] = useState("");
  const [error, setError] = useState<string | null>(null);
  async function add(path: string, name: string, clear: () => void) {
    if (!name.trim()) return;
    setError(null);
    try {
      await bridge.api("POST", s.ws(path), { name });
      clear();
      onChanged();
    } catch (err) {
      setError((err as Error).message);
    }
  }
  return (
    <Dialog open={open} title="Groups and territories" onClose={onClose} footer={<Button onClick={onClose}>Done</Button>}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <p className="muted">Your own ways to sort parties, separate from Tally's groups. Use them to filter lists and the outstanding.</p>
      <div className="two-col">
        <div className="form">
          <h3 className="card-title">Party groups</h3>
          <ul className="plain-list">{lists?.groups.map((g) => <li key={g.id}>{g.name} <span className="cell-sub">{g.parties} parties</span></li>)}</ul>
          <form className="inline-add" onSubmit={(e) => { e.preventDefault(); void add("/party-groups", group, () => setGroup("")); }}>
            <label className="sr-only" htmlFor="new-group">New group</label>
            <TextInput id="new-group" placeholder="New group, for example Key accounts" value={group} onChange={(e) => setGroup(e.target.value)} />
            <Button type="submit" icon="add">Add</Button>
          </form>
        </div>
        <div className="form">
          <h3 className="card-title">Territories</h3>
          <ul className="plain-list">{lists?.territories.map((t) => <li key={t.id}>{t.name} <span className="cell-sub">{t.parties} parties</span></li>)}</ul>
          <form className="inline-add" onSubmit={(e) => { e.preventDefault(); void add("/territories", terr, () => setTerr("")); }}>
            <label className="sr-only" htmlFor="new-terr">New territory</label>
            <TextInput id="new-terr" placeholder="New territory, for example Mysuru North" value={terr} onChange={(e) => setTerr(e.target.value)} />
            <Button type="submit" icon="add">Add</Button>
          </form>
        </div>
      </div>
    </Dialog>
  );
}

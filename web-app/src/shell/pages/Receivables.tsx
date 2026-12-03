import { useEffect, useState } from "react";
import { Badge, Banner, Button, Card, EmptyState, Icon, Loading, PageHeader, Select, Tabs } from "../../ui/kit";
import { Pager, SearchBox, Segmented, useDebounced } from "../../ui/list";
import { dmy, rupees } from "../../ui/money";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import { FreshnessBadge, type Freshness } from "./Tally";
import { CashTab, EntriesTab } from "./money/Entries";
import { BalancesTab, CombinedParty, TogetherSwitch } from "./AllCompanies";
import { Ageing, AgeingBars, BillRow, Bucket, CloseFollowUpDialog, FollowUp, FollowUpRow, inr, Lists, PartyLink, PartyRef } from "./money/shared";

// Payments and receivables: who owes what (and what we owe), by party or by bill, with ageing,
// read from the Tally copy; and the follow-ups to chase it.

type Tab = "receivable" | "payable" | "entries" | "cash" | "follow";
type PartyRow = {
  ledger: string; party: (PartyRef & { collector?: string | null }) | null; bills: number;
  pending_paise: number; overdue_paise: number; oldest_overdue_days: number; disputed: boolean; buckets: Bucket[]; received_not_in_tally_paise?: number;
};
type ListResp = { summary: Ageing; today: string; freshness: Freshness; total: number; parties?: PartyRow[]; bills?: BillRow[] };

export function Receivables() {
  const s = useSession();
  const tabs: { id: Tab; label: string; icon?: "receivables" | "wallet" | "follow-up" | "receipt" | "collections" }[] = [
    { id: "receivable", label: "To receive", icon: "receivables" },
    { id: "payable", label: "To pay", icon: "wallet" },
    { id: "entries", label: "Receipts & payments", icon: "receipt" },
    { id: "cash", label: "Cash with collectors", icon: "collections" },
    ...(s.can("parties") ? [{ id: "follow" as Tab, label: "Follow-ups", icon: "follow-up" as const }] : []),
  ];
  const [tab, setTab] = useState<Tab>(s.tab === "entries" || s.tab === "cash" || s.tab === "follow" ? s.tab : "receivable");
  return (
    <div className="page">
      <PageHeader title="Payments & Receivables" subtitle="Pending bills from your Tally copy, with their age and the follow-ups to collect them." />
      <Tabs tabs={tabs} value={tab} onChange={setTab} label="Receivables" />
      {tab === "follow" ? <FollowUps /> : tab === "entries" ? <EntriesTab /> : tab === "cash" ? <CashTab /> : s.together ? <TogetherOutstanding key={tab} side={tab} /> : <Outstanding key={tab} side={tab} />}
    </div>
  );
}

const LIMIT = 50;

/** All companies together (the Owner's setting): to receive or to pay across the chosen companies
 *  in one window, each party once with each company's amount; or only this business. */
function TogetherOutstanding({ side }: { side: "receivable" | "payable" }) {
  const s = useSession();
  const [view, setView] = useState<"all" | "one">("all");
  const [open, setOpen] = useState<string | null>(null);
  if (open) return <CombinedParty id={open} backLabel={side === "receivable" ? "To receive" : "To pay"} onBack={() => setOpen(null)} />;
  return (
    <div className="form">
      <div className="toolbar"><TogetherSwitch value={view} onChange={setView} /></div>
      {view === "all" ? <BalancesTab side={side} companies={s.groupCompanies} onOpen={setOpen} /> : <Outstanding side={side} />}
    </div>
  );
}

function Outstanding({ side }: { side: "receivable" | "payable" }) {
  const s = useSession();
  const [by, setBy] = useState<"party" | "bill">("party");
  const [q, setQ] = useState("");
  const [bucket, setBucket] = useState("");
  const [overdue, setOverdue] = useState(false);
  const [group, setGroup] = useState("");
  const [territory, setTerritory] = useState("");
  const [person, setPerson] = useState("");
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [by, dq, bucket, overdue, group, territory, person]);
  const lists = useLoad<Lists>(s.can("parties") ? s.ws("/party-lists") : null);
  const qs = new URLSearchParams({ side, by, q: dq, bucket, group_id: group, territory_id: territory, person, limit: String(LIMIT), offset: String(offset) });
  if (overdue) qs.set("overdue", "true");
  const r = useLoad<ListResp>(s.ws(`/receivables?${qs}`));
  const word = side === "receivable" ? "to receive" : "to pay";
  const filtered = !!(dq || bucket || overdue || group || territory || person);

  return (
    <div className="form">
      {r.data ? (
        <div className="two-col two-col-wide">
          <Card title={side === "receivable" ? "To receive, by age of bill" : "To pay, by age of bill"} actions={<FreshnessBadge f={r.data.freshness} />}>
            <div className="ageing-head">
              <div className="stat"><span className="stat-head">Total {word}{filtered ? " (filtered)" : ""}</span><span className="stat-value num">{inr(r.data.summary.total_paise)}</span></div>
              <div className="stat"><span className="stat-head">Overdue</span><span className="stat-value num">{inr(r.data.summary.overdue_paise)}</span></div>
              {r.data.summary.disputed_paise ? <div className="stat"><span className="stat-head">Disputed</span><span className="stat-value num">{inr(r.data.summary.disputed_paise)}</span></div> : null}
            </div>
            <AgeingBars a={r.data.summary} onPick={setBucket} active={bucket} />
            <p className="cell-sub">Age counts from the bill date. Press a bar to see only those bills.</p>
          </Card>
        </div>
      ) : null}
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder={by === "party" ? "Search party" : "Search party or bill number"} />
        <div className="filters">
          <Segmented label="Show" value={by} onChange={setBy} options={[{ id: "party", label: "By party" }, { id: "bill", label: "By bill" }]} />
          {lists.data?.groups.length ? (
            <>
              <label className="sr-only" htmlFor="r-group">Party group</label>
              <Select id="r-group" value={group} onChange={(e) => setGroup(e.target.value)}>
                <option value="">All groups</option>
                {lists.data.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </Select>
            </>
          ) : null}
          {lists.data?.territories.length ? (
            <>
              <label className="sr-only" htmlFor="r-terr">Territory</label>
              <Select id="r-terr" value={territory} onChange={(e) => setTerritory(e.target.value)}>
                <option value="">All territories</option>
                {lists.data.territories.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
              </Select>
            </>
          ) : null}
          {s.scope("receivables") === "workspace" && lists.data?.people.length ? (
            <>
              <label className="sr-only" htmlFor="r-person">Person in charge</label>
              <Select id="r-person" value={person} onChange={(e) => setPerson(e.target.value)}>
                <option value="">Anyone in charge</option>
                {lists.data.people.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
              </Select>
            </>
          ) : null}
          <label className="check"><input type="checkbox" checked={overdue} onChange={(e) => setOverdue(e.target.checked)} /> Overdue only</label>
          {bucket ? <Button size="sm" variant="ghost" icon="close" onClick={() => setBucket("")}>Clear age filter</Button> : null}
        </div>
      </div>
      {r.error ? <Banner tone="danger">{r.error}</Banner> : !r.data || (by === "party" ? !r.data.parties : !r.data.bills) ? <Loading /> : r.data.total === 0 ? (
        <EmptyState icon="receivables" title={filtered ? "Nothing matches" : `Nothing ${word}`}>
          {!filtered ? <p>{r.data.freshness.state === "never" ? "Connect Tally and sync to see pending bills here." : "All bills are settled in Tally."}</p> : null}
        </EmptyState>
      ) : by === "party" ? (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr><th>Party</th><th className="num-col hide-sm">Bills</th><th className="num-col">Pending</th><th className="num-col">Overdue</th><th className="hide-sm">Oldest overdue</th></tr>
              </thead>
              <tbody>
                {r.data.parties!.map((p) => (
                  <tr key={p.ledger}>
                    <td>
                      <PartyLink party={p.party} fallback={p.ledger} />
                      <div className="cell-sub">{p.party?.collector ? `Collector: ${p.party.collector}` : p.party?.phone ?? ""} {p.disputed ? <Badge tone="warning">Disputed bill</Badge> : null} {p.received_not_in_tally_paise ? <Badge tone="info">{inr(p.received_not_in_tally_paise)} received, not in Tally yet</Badge> : null}</div>
                    </td>
                    <td className="num num-col hide-sm">{p.bills}</td>
                    <td className="num num-col">{rupees(p.pending_paise)}</td>
                    <td className="num num-col">{p.overdue_paise ? rupees(p.overdue_paise) : "—"}</td>
                    <td className="hide-sm">{p.oldest_overdue_days ? `${p.oldest_overdue_days} days` : "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={LIMIT} total={r.data.total} onChange={setOffset} />
        </>
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr><th>Party</th><th>Bill</th><th className="hide-sm">Bill date</th><th>Due</th><th className="num-col">Pending</th></tr>
              </thead>
              <tbody>
                {r.data.bills!.map((b) => (
                  <tr key={`${b.ledger}|${b.bill}`}>
                    <td><PartyLink party={b.party} fallback={b.ledger} /></td>
                    <td className="mono">{b.bill || "On account"} {b.disputed ? <Badge tone="warning">Disputed</Badge> : null} {b.received_not_in_tally_paise ? <Badge tone="info">{inr(b.received_not_in_tally_paise)} received in Vahikosha</Badge> : null}</td>
                    <td className="num hide-sm">{dmy(b.bill_date)}</td>
                    <td className="num">{dmy(b.due_date)} {b.overdue_days ? <Badge tone="danger">{b.overdue_days} days overdue</Badge> : null}</td>
                    <td className="num num-col">{rupees(b.pending_paise)}</td>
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

type View = "today" | "promises" | "disputes" | "open" | "all";

function FollowUps() {
  const s = useSession();
  const [view, setView] = useState<View>("today");
  const [mine, setMine] = useState(s.scope("parties") !== "workspace");
  const [closing, setClosing] = useState<FollowUp | null>(null);
  const list = useLoad<{ follow_ups: FollowUp[] }>(s.ws(`/follow-ups?view=${view}${mine ? "&mine=true" : ""}`));
  const canClose = s.can("receivables", "create") || s.can("parties", "edit");
  return (
    <div className="form">
      <div className="toolbar">
        <Segmented
          label="Which follow-ups"
          value={view}
          onChange={setView}
          options={[
            { id: "today", label: "Due today" },
            { id: "promises", label: "Promises" },
            { id: "disputes", label: "Disputes" },
            { id: "open", label: "All open" },
            { id: "all", label: "History" },
          ]}
        />
        {s.scope("parties") === "workspace" ? (
          <label className="check"><input type="checkbox" checked={mine} onChange={(e) => setMine(e.target.checked)} /> Only mine</label>
        ) : null}
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.follow_ups.length === 0 ? (
        <EmptyState icon="follow-up" title={view === "today" ? "Nothing due today" : "Nothing here"}>
          <p>Add a follow-up from a party's page: a call note, a promise to pay, a dispute or a balance confirmation.</p>
        </EmptyState>
      ) : (
        <ul className="fu-list">
          {list.data.follow_ups.map((f) => <FollowUpRow key={f.id} f={f} onClose={canClose ? setClosing : undefined} />)}
        </ul>
      )}
      <p className="cell-sub"><Icon name="status-info" size={16} /> A promise counts as kept once receipts in Tally from the promise day onwards add up to the amount.</p>
      <CloseFollowUpDialog f={closing} onClose={() => setClosing(null)} onSaved={() => void list.reload()} />
    </div>
  );
}

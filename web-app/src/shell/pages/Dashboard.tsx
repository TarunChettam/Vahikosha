import type { ReactNode } from "react";
import { Health } from "../../bridge";
import { Badge, Button, Card, Icon, PageHeader } from "../../ui/kit";
import { IconName } from "../../ui/icons";
import { SectionId } from "../nav";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import type { Freshness, Status as TallyStatus } from "./Tally";
import { FreshnessBadge } from "./Tally";
import { Ageing, AgeingBars, inr, PartyLink, PartyRef, TrendColumns } from "./money/shared";

type Counts = { due_today: number; promises_due_today: number; promises_broken: number; open_disputes: number };
type Dash = {
  today: string; role: string;
  receivable?: Ageing; payable?: { total_paise: number; due_7_days_paise: number };
  top_overdue?: { ledger: string; party: PartyRef | null; overdue_paise: number; oldest_overdue_days: number }[];
  collections?: { today_paise: number; month_paise: number; trend: { date: string; paise: number }[]; source: string };
  follow_ups?: Counts; my_follow_ups?: Counts; parties?: number;
  tally?: { company: string | null; freshness: Freshness };
};

type Attachments = { attachments: { status: string }[] };
type Backups = { backups: { created_at: number; status: string }[] };

function Stat({ icon, label, value, tone, note, action }: { icon: IconName; label: string; value: string; tone: "success" | "warning" | "neutral" | "danger"; note?: string; action?: ReactNode }) {
  return (
    <Card>
      <div className="stat">
        <span className="stat-head"><Icon name={icon} size={16} /> {label}</span>
        <span className="stat-value"><Badge tone={tone}>{value}</Badge></span>
        {note ? <span className="cell-sub">{note}</span> : null}
        {action}
      </div>
    </Card>
  );
}

export function Dashboard({ health, online, onGo }: { health: Health | null; online: boolean; onGo: (s: SectionId) => void }) {
  const s = useSession();
  const devices = useLoad<Attachments>(s.can("devices") ? s.ws("/devices") : null);
  const backups = useLoad<Backups>(s.can("data") ? s.ws("/backups") : null);
  const tally = useLoad<TallyStatus>(s.can("tally", "view") ? s.ws("/tally") : null);
  const dash = useLoad<Dash>(s.ws("/dashboard"));
  const pending = devices.data?.attachments.filter((a) => a.status === "pending").length ?? 0;
  const lastBackup = backups.data?.backups.find((b) => b.status === "good");
  const hour = new Date().getHours();
  const greet = hour < 12 ? "Good morning" : hour < 17 ? "Good afternoon" : "Good evening";

  return (
    <div className="page">
      <PageHeader title={`${greet}, ${s.me.user.display_name.split(" ")[0]}`} subtitle={`${s.workspace.name} · ${s.workspace.role_name}`} />
      {dash.data?.receivable || dash.data?.follow_ups ? <MoneyTiles d={dash.data} onGo={onGo} /> : null}
      <div className="grid-cards">
        <Stat icon="server" label="Office server" value={online ? "Connected" : "Not reachable"} tone={online ? "success" : "danger"} note={health ? `Version ${health.version} · data format ${health.schema_version}` : undefined} />
        {s.can("devices") ? (
          <Stat
            icon="devices"
            label="Pending approvals"
            value={pending ? `${pending} device${pending > 1 ? "s" : ""} waiting` : "None"}
            tone={pending ? "warning" : "success"}
            action={pending && s.can("users") ? <div><Button size="sm" variant="ghost" onClick={() => onGo("administration")}>Review devices</Button></div> : undefined}
          />
        ) : null}
        {s.can("data") ? (
          <Stat
            icon="backup"
            label="Backup"
            value={lastBackup ? "Backed up" : "No backup yet"}
            tone={lastBackup ? "success" : "warning"}
            note={lastBackup ? new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(lastBackup.created_at) : "Make your first backup in Data Management."}
            action={!lastBackup ? <div><Button size="sm" variant="ghost" onClick={() => onGo("data")}>Back up now</Button></div> : undefined}
          />
        ) : null}
        {tally.data ? <TallyStat st={tally.data} onGo={() => onGo("tally")} /> : null}
      </div>
      {dash.data ? <Business d={dash.data} onGo={onGo} /> : null}
    </div>
  );
}

const TALLY_PRODUCT: Record<string, string> = { tally_prime: "TallyPrime", tally_erp9: "Tally.ERP 9" };

function TallyStat({ st, onGo }: { st: TallyStatus; onGo: () => void }) {
  const l = st.link;
  const label = TALLY_PRODUCT[l?.product ?? ""] ?? "Tally";
  const open = <div><Button size="sm" variant="ghost" onClick={onGo}>{l?.company_name ? "Open Tally data" : "Connect Tally"}</Button></div>;
  if (!l?.company_name) return <Stat icon="tally" label={label} value="Not connected" tone="neutral" note="Connect your Tally company to see ledgers, stock and outstanding here." action={open} />;
  const when = st.freshness.last_success_at ? new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(st.freshness.last_success_at) : null;
  const failed = st.last_run?.status === "failed";
  const [value, tone]: [string, "success" | "warning" | "neutral" | "danger"] = st.running
    ? ["Syncing", "neutral"]
    : failed ? ["Not reachable", "warning"]
    : st.freshness.state === "live" ? ["Live", "success"]
    : st.freshness.state === "cached" ? ["Cached", "success"]
    : st.freshness.state === "stale" ? ["Stale", "warning"]
    : ["Not synced yet", "neutral"];
  return <Stat icon="tally" label={label} value={value} tone={tone} note={`${l.company_name}${when ? ` · last good sync ${when}` : ""}`} action={open} />;
}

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

/** The money row: what is pending, what came in, and what needs chasing today. */
function MoneyTiles({ d, onGo }: { d: Dash; onGo: (s: SectionId) => void }) {
  const f = d.my_follow_ups;
  const chase = f ? f.due_today + f.promises_due_today + f.promises_broken : 0;
  return (
    <div className="grid-cards">
      {d.receivable ? (
        <Tile icon="receivables" label="To receive" value={inr(d.receivable.total_paise)} onClick={() => onGo("receivables")}
          note={d.receivable.overdue_paise ? `Overdue ${inr(d.receivable.overdue_paise)}` : "Nothing overdue"} />
      ) : null}
      {d.collections ? (
        <Tile icon="collections" label="Collected today" value={inr(d.collections.today_paise)} note={`This month ${inr(d.collections.month_paise)} · from Tally receipts`} />
      ) : null}
      {d.payable && d.payable.total_paise ? (
        <Tile icon="wallet" label="To pay" value={inr(d.payable.total_paise)} onClick={() => onGo("receivables")}
          note={d.payable.due_7_days_paise ? `Due in 7 days ${inr(d.payable.due_7_days_paise)}` : "Nothing due in 7 days"} />
      ) : null}
      {f ? (
        <Tile icon="follow-up" label="My follow-ups today" value={String(chase)} onClick={() => onGo("receivables")}
          note={[f.promises_broken ? `${f.promises_broken} broken promise${f.promises_broken > 1 ? "s" : ""}` : "", f.promises_due_today ? `${f.promises_due_today} promise${f.promises_due_today > 1 ? "s" : ""} due` : ""].filter(Boolean).join(" · ") || "Calls, visits and promises due"} />
      ) : null}
    </div>
  );
}

function Business({ d, onGo }: { d: Dash; onGo: (s: SectionId) => void }) {
  const team = useSession().scope("parties") !== "own";
  if (!d.receivable && !d.collections) {
    return d.parties != null ? null : (
      <Card title="Coming next">
        <p className="muted">Outstanding, collections, orders, dispatches, low stock and service requests appear here as each section is built. What you see depends on your role.</p>
      </Card>
    );
  }
  return (
    <div className="two-col">
      {d.receivable ? (
        <Card title="To receive, by age of bill" actions={d.tally ? <FreshnessBadge f={d.tally.freshness} /> : undefined}>
          {d.receivable.total_paise ? <AgeingBars a={d.receivable} /> : <p className="muted">Nothing pending from customers.</p>}
        </Card>
      ) : null}
      {d.collections ? (
        <Card title="Collections, last 30 days">
          <TrendColumns points={d.collections.trend} label="Collections" />
        </Card>
      ) : null}
      {d.top_overdue ? (
        <Card title="Chase first" actions={<Button size="sm" variant="ghost" onClick={() => onGo("receivables")}>All outstanding</Button>}>
          {d.top_overdue.length === 0 ? <p className="muted">No overdue bills. Disputed bills are left out.</p> : (
            <ul className="plain-list rank-list">
              {d.top_overdue.map((t) => (
                <li key={t.ledger}>
                  <div>
                    <PartyLink party={t.party} fallback={t.ledger} />
                    <div className="cell-sub">Oldest {t.oldest_overdue_days} days overdue</div>
                  </div>
                  <span className="num cell-main">{inr(t.overdue_paise)}</span>
                </li>
              ))}
            </ul>
          )}
        </Card>
      ) : null}
      {d.follow_ups ? (
        <Card title={team ? "Follow-ups, whole team" : "My follow-ups"}>
          <dl className="kv">
            <dt>Due today or earlier</dt><dd className="num">{d.follow_ups.due_today}</dd>
            <dt>Promises due today</dt><dd className="num">{d.follow_ups.promises_due_today}</dd>
            <dt>Promises broken</dt><dd className="num">{d.follow_ups.promises_broken}</dd>
            <dt>Open disputes</dt><dd className="num">{d.follow_ups.open_disputes}</dd>
          </dl>
        </Card>
      ) : null}
    </div>
  );
}

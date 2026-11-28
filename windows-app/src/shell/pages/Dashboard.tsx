import type { ReactNode } from "react";
import { Health } from "../../bridge";
import { Badge, Button, Card, Icon, PageHeader } from "../../ui/kit";
import { IconName } from "../../ui/icons";
import { SectionId } from "../nav";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import type { Status as TallyStatus } from "./Tally";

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
  const pending = devices.data?.attachments.filter((a) => a.status === "pending").length ?? 0;
  const lastBackup = backups.data?.backups.find((b) => b.status === "good");
  const hour = new Date().getHours();
  const greet = hour < 12 ? "Good morning" : hour < 17 ? "Good afternoon" : "Good evening";

  return (
    <div className="page">
      <PageHeader title={`${greet}, ${s.me.user.display_name.split(" ")[0]}`} subtitle={`${s.workspace.name} · ${s.workspace.role_name}`} />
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
        <Stat icon="sync-ok" label="Phones and sync" value="Ready" tone="neutral" note="Phones sync with the office server once paired." />
      </div>
      <Card title="Coming next">
        <p className="muted">Outstanding, collections, orders, dispatches, low stock and service requests appear here as each section is built. What you see depends on your role.</p>
      </Card>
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

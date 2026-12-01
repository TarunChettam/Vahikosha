import { useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, EmptyState, formatDateTime, Loading } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";

function describe(d: unknown): string {
  if (!d || typeof d !== "object") return "";
  return Object.entries(d as Record<string, unknown>)
    .filter(([, v]) => v !== null && v !== undefined)
    .map(([k, v]) => `${k.replace(/_/g, " ")}: ${typeof v === "object" ? JSON.stringify(v) : String(v)}`)
    .join(" · ");
}

type Entry = { seq: number; at: number; action: string; entity_type: string; entity_id: string | null; detail: unknown; actor: string | null; device_id: string | null };

const ACTION_LABEL: Record<string, string> = {
  "setup.complete": "Set up the business",
  "auth.login": "Signed in",
  "auth.password_changed": "Changed password",
  "auth.app_code_enabled": "Turned on app code",
  "member.added": "Added a person",
  "member.updated": "Changed a person",
  "role.permissions_set": "Changed a role",
  "device.pairing_code_created": "Made a pairing code",
  "device.pair_requested": "Device asked to connect",
  "device.approve": "Approved a device",
  "device.reject": "Rejected a device",
  "device.revoke": "Removed device access",
  "device.reactivate": "Approved a device again",
  "device.detach": "Detached a device",
  "device.transfer": "Moved a device to another person",
  "business.updated": "Changed business details",
  "workspace.created": "Added a business",
  "support.granted": "Gave Vahikosha Support access",
  "support.revoked": "Ended Vahikosha Support access",
  "branch.created": "Added a branch",
  "backup.created": "Made a backup",
};

export function AuditLog() {
  const s = useSession();
  const first = useLoad<{ entries: Entry[] }>(s.ws("/audit?limit=50"));
  const [older, setOlder] = useState<Entry[]>([]);
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);

  if (first.error) return <Banner tone="danger">{first.error}</Banner>;
  if (!first.data) return <Loading />;
  const rows = [...first.data.entries, ...older];

  async function more() {
    const last = rows[rows.length - 1];
    if (!last) return;
    setBusy(true);
    try {
      const r = await bridge.api<{ entries: Entry[] }>("GET", s.ws(`/audit?limit=50&before_seq=${last.seq}`));
      setOlder((o) => [...o, ...r.entries]);
      if (r.entries.length < 50) setDone(true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="form">
      <p className="muted">Every change is recorded here and cannot be edited or deleted. Each entry is linked to the one before it, so tampering is detected.</p>
      {rows.length === 0 ? (
        <EmptyState icon="audit-log" title="Nothing recorded yet" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead><tr><th>#</th><th>When</th><th>Who</th><th>What</th><th>Details</th></tr></thead>
            <tbody>
              {rows.map((e) => (
                <tr key={e.seq}>
                  <td className="num muted">{e.seq}</td>
                  <td>{formatDateTime(e.at)}</td>
                  <td>{e.actor ?? <span className="muted">Device</span>}</td>
                  <td>{ACTION_LABEL[e.action] ?? e.action}</td>
                  <td className="cell-sub" style={{ maxWidth: 480, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={describe(e.detail)}>{describe(e.detail)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {rows.length >= 50 && !done ? <div><Button busy={busy} onClick={more}>Show older</Button></div> : null}
    </div>
  );
}

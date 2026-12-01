import { useState } from "react";
import { bridge } from "../../bridge";
import { Badge, Banner, Button, Card, CopyButton, EmptyState, formatDateTime, Loading, PageHeader } from "../../ui/kit";
import { useSession } from "../session";
import { useLoad } from "../useLoad";

type Backup = { id: string; folder: string; created_at: number; kind: string; size: number; schema_version: number; status: string };
type List = { backups: Backup[]; folder: string; keep: number };

const size = (b: number) => (b > 1e9 ? `${(b / 1e9).toFixed(1)} GB` : b > 1e6 ? `${(b / 1e6).toFixed(1)} MB` : `${Math.max(1, Math.round(b / 1e3))} KB`);

export function DataManagement() {
  const s = useSession();
  const list = useLoad<List>(s.ws("/backups"));
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ tone: "success" | "danger"; text: string } | null>(null);

  async function backupNow() {
    setBusy(true);
    setMsg(null);
    try {
      await bridge.api("POST", s.ws("/backups"));
      setMsg({ tone: "success", text: "Backup made and checked." });
      await list.reload();
    } catch (e) {
      setMsg({ tone: "danger", text: (e as Error).message });
    } finally {
      setBusy(false);
    }
  }

  const latest = list.data?.backups[0];
  const stale = !latest || Date.now() - latest.created_at > 36 * 3600 * 1000;

  return (
    <div className="page">
      <PageHeader
        title="Data Management"
        subtitle="Backups are made on the Vahikosha server every day and checked before they are kept."
        actions={s.can("data", "create") ? <Button variant="primary" icon="backup" busy={busy} onClick={backupNow}>Back up now</Button> : undefined}
      />
      {msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}
      {list.error ? <Banner tone="danger">{list.error}</Banner> : null}
      {!list.data ? (
        <Loading />
      ) : (
        <>
          {stale ? (
            <Banner tone="warning" title={latest ? "The last backup is more than a day old" : "No backup yet"}>
              Vahikosha makes one automatically each day. You can make one now.
            </Banner>
          ) : (
            <Banner tone="success" title="Backed up">Last backup {formatDateTime(latest!.created_at)}. The newest {list.data.keep} backups are kept.</Banner>
          )}
          <Card title="Backups on the server">
            {list.data.backups.length === 0 ? (
              <EmptyState icon="backup" title="No backups yet" />
            ) : (
              <div className="table-wrap">
                <table className="table">
                  <thead><tr><th>When</th><th>How</th><th>Size</th><th>Check</th><th>Folder</th></tr></thead>
                  <tbody>
                    {list.data.backups.map((b) => (
                      <tr key={b.id}>
                        <td className="cell-main">{formatDateTime(b.created_at)}</td>
                        <td>{b.kind === "scheduled" ? "Daily" : "By hand"}</td>
                        <td className="num">{size(b.size)}</td>
                        <td><Badge tone="success">Checked</Badge></td>
                        <td className="mono cell-sub">{b.folder}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            <div className="toolbar" style={{ marginTop: 12 }}>
              <span className="cell-sub">On the server: <span className="mono">{list.data.folder}</span></span>
              <CopyButton text={list.data.folder} label="Copy folder path" />
            </div>
          </Card>
          <div className="grid-cards" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(360px, 1fr))" }}>
            <Card title="Keep a copy somewhere else">
              <p>The server also copies each backup to separate cloud storage every night. Backups stay encrypted; they open only with your recovery code.</p>
              <p className="muted" style={{ marginTop: 8 }}>Google Drive backup comes with the Standard and Pro plans in Phase 8.</p>
            </Card>
            <Card title="Restore on a new server">
              <ol style={{ margin: 0, paddingLeft: 20, display: "grid", gap: 6 }}>
                <li>Set up a new server with the Vahikosha setup kit and stop the Vahikosha service.</li>
                <li>Copy a backup folder to the new server.</li>
                <li>Run <span className="mono">vahikosha-server restore --from &lt;backup folder&gt; --out restored.key</span> and install the key as the setup guide says.</li>
                <li>Type the Owner’s recovery code when asked, then start the service.</li>
              </ol>
              <p className="muted" style={{ marginTop: 8 }}>Paired devices keep working once vahikosha.in points at the new server. Anything already on the new server is moved aside, never deleted.</p>
            </Card>
          </div>
        </>
      )}
    </div>
  );
}

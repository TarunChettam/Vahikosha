import { useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Badge, Banner, Button, Dialog, Field, formatDateTime, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";

type Settings = { enabled: boolean; office_address: string; server_name: string; phone_host: string; phone_port: number; ca_pem: string };
type Status = {
  state: "off" | "connecting" | "connected" | "error" | "";
  route: string | null;
  connected_since: number | null;
  last_error: string | null;
  last_error_at: number | null;
  phones_joined: number;
  phones_refused: number;
};
type Relay = { settings: Settings | null; status: Status; outside: { url: string } | null };

const STATE: Record<string, { label: string; tone: "success" | "warning" | "danger" | "neutral" }> = {
  connected: { label: "Connected", tone: "success" },
  connecting: { label: "Connecting", tone: "warning" },
  error: { label: "Not connected", tone: "danger" },
  off: { label: "Off", tone: "neutral" },
};

/** Phones away from the office reach it through the Vahikosha relay. Owner and Admin set it up. */
export function OutsideAccess() {
  const s = useSession();
  const r = useLoad<Relay>(s.ws("/relay"));
  const [editing, setEditing] = useState(false);
  const canManage = s.can("devices", "manage");
  if (r.error || !r.data) return null;
  const { settings, status } = r.data;
  const st = STATE[status.state] ?? { label: "Off", tone: "neutral" as const };

  return (
    <section className="card" aria-labelledby="outside-title">
      <div className="toolbar">
        <div>
          <h3 id="outside-title" className="card-title">Working from outside the office <Badge tone={st.tone}>{st.label}</Badge></h3>
          <p className="muted">
            {status.state === "connected"
              ? `Approved phones can sync from anywhere. Since ${formatDateTime(status.connected_since)}: ${status.phones_joined} connections let in, ${status.phones_refused} refused.`
              : settings?.enabled
                ? status.last_error ?? "Connecting to the relay…"
                : "Phones sync only on the office Wi-Fi. Switch this on to let approved phones sync from anywhere."}
          </p>
        </div>
        <div className="panel-actions">
          <Button size="sm" variant="ghost" icon="refresh" onClick={() => void r.reload()}>Refresh</Button>
          {canManage ? <Button size="sm" variant="secondary" icon="edit" onClick={() => setEditing(true)}>{settings ? "Change" : "Set up"}</Button> : null}
        </div>
      </div>
      {status.state === "connected" ? (
        <p className="muted">Only phones you approved get in, each with its own certificate from this office. Removing a phone's access stops it at once, inside and outside the office. The relay passes on encrypted data only and cannot read it.</p>
      ) : null}
      {editing ? <SetupDialog current={settings} onClose={() => { setEditing(false); void r.reload(); }} /> : null}
    </section>
  );
}

function SetupDialog({ current, onClose }: { current: Settings | null; onClose: () => void }) {
  const s = useSession();
  const [f, setF] = useState<Settings>(
    current ?? { enabled: true, office_address: "", server_name: "", phone_host: "", phone_port: 443, ca_pem: "" },
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function save() {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("PUT", s.ws("/relay"), { ...f, phone_port: Number(f.phone_port) });
      onClose();
    } catch (err) {
      setError((err as BridgeError).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open
      size="lg"
      title="Working from outside the office"
      onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} onClick={save}>Save</Button></>}
    >
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <p>Enter the relay details from Vahikosha Support. Nothing on your office router needs to change: this PC connects out to the relay.</p>
      <div className="form-row">
        <Field label="Relay address" hint="For example relay.vahikosha.in:7443" required>
          {(p) => <TextInput {...p} value={f.office_address} onChange={(e) => setF({ ...f, office_address: e.target.value })} />}
        </Field>
        <Field label="Relay certificate name" hint="For example relay.vahikosha.in" required>
          {(p) => <TextInput {...p} value={f.server_name} onChange={(e) => setF({ ...f, server_name: e.target.value })} />}
        </Field>
      </div>
      <div className="form-row">
        <Field label="Address phones use" hint="For example r.vahikosha.in" required>
          {(p) => <TextInput {...p} value={f.phone_host} onChange={(e) => setF({ ...f, phone_host: e.target.value })} />}
        </Field>
        <Field label="Phone port" hint="Usually 443" required>
          {(p) => <TextInput {...p} inputMode="numeric" value={String(f.phone_port)} onChange={(e) => setF({ ...f, phone_port: Number(e.target.value.replace(/\D/g, "")) || 0 })} />}
        </Field>
      </div>
      <Field label="Relay security certificate" hint="Paste the whole text, from -----BEGIN CERTIFICATE----- to the end." required>
        {(p) => <textarea {...p} className="input mono" rows={6} value={f.ca_pem} onChange={(e) => setF({ ...f, ca_pem: e.target.value })} />}
      </Field>
      <label className="check">
        <input type="checkbox" checked={f.enabled} onChange={(e) => setF({ ...f, enabled: e.target.checked })} /> Let approved phones sync from outside the office
      </label>
    </Dialog>
  );
}

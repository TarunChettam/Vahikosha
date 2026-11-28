import { useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Badge, Banner, Button, CopyButton, Dialog, EmptyState, Field, formatDateTime, formatFingerprint, Loading, Select } from "../../../ui/kit";
import { Qr } from "../../../ui/Qr";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { OutsideAccess } from "./OutsideAccess";
import { Attachment, Member } from "./types";

const STATUS: Record<string, { label: string; tone: "warning" | "success" | "danger" | "neutral" }> = {
  pending: { label: "Waiting for approval", tone: "warning" },
  active: { label: "Approved", tone: "success" },
  rejected: { label: "Rejected", tone: "danger" },
  revoked: { label: "Access removed", tone: "danger" },
  detached: { label: "Detached", tone: "neutral" },
  replaced: { label: "Replaced", tone: "neutral" },
};

export function Devices({ onChanged }: { onChanged: () => void }) {
  const s = useSession();
  const list = useLoad<{ attachments: Attachment[] }>(s.ws("/devices"));
  const [pairing, setPairing] = useState(false);
  const [acting, setActing] = useState<{ a: Attachment; action: "approve" | "reject" | "revoke" | "reactivate" } | null>(null);
  const [msg, setMsg] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const canApprove = s.can("devices", "approve");
  const canManage = s.can("devices", "manage");

  if (list.error) return <Banner tone="danger">{list.error}</Banner>;
  if (!list.data) return <Loading />;
  const rows = list.data.attachments;

  async function act() {
    if (!acting) return;
    try {
      await bridge.api("POST", s.ws(`/devices/attachments/${acting.a.attachment_id}/${acting.action}`), { version: acting.a.version });
      setMsg({ tone: "success", text: `${acting.a.device.name}: ${acting.action === "approve" ? "approved" : acting.action === "reject" ? "rejected" : acting.action === "revoke" ? "access removed, and signed out now" : "approved again"}.` });
    } catch (err) {
      const be = err as BridgeError;
      setMsg({ tone: "danger", text: be.code === "conflict" ? "This device changed meanwhile. The list has been refreshed; try again." : be.message });
    }
    setActing(null);
    await list.reload();
    onChanged();
  }

  return (
    <div className="form">
      <div className="toolbar">
        <p className="muted">Only approved devices can sign in. Check the device number with the person before approving.</p>
        {s.can("devices", "assign") ? <Button variant="primary" icon="qr-code" onClick={() => setPairing(true)}>Pair a device</Button> : null}
      </div>
      {msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}
      <OutsideAccess />
      {rows.length === 0 ? (
        <EmptyState icon="devices" title="No devices yet" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr><th>Device</th><th>Person</th><th>Status</th><th>Requested</th><th>Last seen</th><th className="actions"><span className="sr-only">Actions</span></th></tr>
            </thead>
            <tbody>
              {rows.map((a) => {
                const st = STATUS[a.status] ?? { label: a.status, tone: "neutral" as const };
                return (
                  <tr key={a.attachment_id}>
                    <td>
                      <div className="cell-main">{a.device.name}</div>
                      <div className="cell-sub">{a.device.platform === "android" ? "Android phone" : "Windows PC"}{a.device.app_version ? ` · app ${a.device.app_version}` : ""}{a.device.id === s.me.device_id ? " · this PC" : ""}</div>
                    </td>
                    <td>{a.user.display_name}</td>
                    <td><Badge tone={st.tone}>{st.label}</Badge></td>
                    <td>{formatDateTime(a.requested_at)}</td>
                    <td>{formatDateTime(a.device.last_seen_at)}</td>
                    <td className="actions">
                      {a.status === "pending" && canApprove ? (
                        <>
                          <Button size="sm" variant="ghost" icon="reject" onClick={() => setActing({ a, action: "reject" })}>Reject</Button>
                          <Button size="sm" variant="primary" icon="approve" onClick={() => setActing({ a, action: "approve" })}>Approve</Button>
                        </>
                      ) : null}
                      {a.status === "active" && canManage && a.device.id !== s.me.device_id ? (
                        <Button size="sm" variant="danger" icon="lock" onClick={() => setActing({ a, action: "revoke" })}>Remove access</Button>
                      ) : null}
                      {a.status === "revoked" && canApprove ? (
                        <Button size="sm" variant="ghost" onClick={() => setActing({ a, action: "reactivate" })}>Approve again</Button>
                      ) : null}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {pairing ? <PairDialog onClose={() => { setPairing(false); void list.reload(); onChanged(); }} /> : null}
      <Dialog
        open={acting !== null}
        size="sm"
        title={acting ? { approve: "Approve this device?", reject: "Reject this device?", revoke: "Remove access?", reactivate: "Approve again?" }[acting.action] : ""}
        onClose={() => setActing(null)}
        footer={<><Button onClick={() => setActing(null)}>Cancel</Button><Button variant={acting?.action === "revoke" || acting?.action === "reject" ? "danger" : "primary"} onClick={act}>{acting ? { approve: "Approve", reject: "Reject", revoke: "Remove access", reactivate: "Approve again" }[acting.action] : ""}</Button></>}
      >
        {acting ? (
          <p>
            <strong>{acting.a.device.name}</strong> for {acting.a.user.display_name}.{" "}
            {acting.action === "approve" ? "Ask them to read out the device number on their screen and make sure it was them who asked." : acting.action === "revoke" ? "They are signed out on that device at once. Unsent changes on a phone stay on the phone until access is given back." : ""}
          </p>
        ) : null}
      </Dialog>
    </div>
  );
}

type Code = { code: string; expires_at: number; qr_payload: { v: number; code: string; cert_sha256: string; hosts: string[]; port: number } };

function PairDialog({ onClose }: { onClose: () => void }) {
  const s = useSession();
  const members = useLoad<{ members: Member[] }>(s.ws("/members"));
  const [userId, setUserId] = useState("");
  const [code, setCode] = useState<Code | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const active = members.data?.members.filter((m) => m.status === "active") ?? [];

  async function create() {
    const uid = userId || active[0]?.user_id;
    if (!uid) return;
    setBusy(true);
    setError(null);
    try {
      setCode(await bridge.api<Code>("POST", s.ws("/devices/pairing-codes"), { user_id: uid }));
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  const who = active.find((m) => m.user_id === (userId || active[0]?.user_id));
  const payload = code ? JSON.stringify(code.qr_payload) : "";
  const address = code?.qr_payload.hosts[0];

  return (
    <Dialog open size="lg" title="Pair a device" onClose={onClose} footer={<Button onClick={onClose}>{code ? "Done" : "Cancel"}</Button>}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {!code ? (
        <>
          <p>Make a one-time pairing code for the person who will use the device. It expires in 10 minutes. You will still approve the device after it connects.</p>
          <Field label="Who will use the device?">
            {(p) => (
              <Select {...p} value={userId || active[0]?.user_id || ""} onChange={(e) => setUserId(e.target.value)}>
                {active.map((m) => <option key={m.user_id} value={m.user_id}>{m.display_name} · {m.role_name}</option>)}
              </Select>
            )}
          </Field>
          <div><Button variant="primary" icon="qr-code" busy={busy} onClick={create} disabled={!active.length}>Make pairing code</Button></div>
        </>
      ) : (
        <div className="form-row" style={{ alignItems: "start" }}>
          <div style={{ display: "grid", gap: 12, justifyItems: "start" }}>
            <p><strong>Phone:</strong> open Vahikosha and scan this code.</p>
            <Qr text={payload} label={`Pairing QR code for ${who?.display_name ?? "this person"}`} />
            <CopyButton text={payload} label="Copy pairing details" />
          </div>
          <div style={{ display: "grid", gap: 12 }}>
            <p><strong>PC:</strong> choose “Connect to the office PC” and enter:</p>
            <dl className="kv">
              <dt>Address</dt><dd className="mono">{address ? (code.qr_payload.port === 8471 ? address : `${address}:${code.qr_payload.port}`) : "This PC’s network address"}</dd>
              <dt>Pairing code</dt><dd className="mono" style={{ fontSize: 20, letterSpacing: "0.1em" }}>{code.code}</dd>
              <dt>For</dt><dd>{who?.display_name}</dd>
              <dt>Expires</dt><dd>{formatDateTime(code.expires_at)}</dd>
            </dl>
            <div>
              <p className="field-label">Security check number</p>
              <p className="fingerprint">{formatFingerprint(code.qr_payload.cert_sha256)}</p>
            </div>
            <Banner tone="info">Read the code to them in person or on a call you trust. Anyone with it can ask to connect, but cannot sign in until you approve.</Banner>
          </div>
        </div>
      )}
    </Dialog>
  );
}

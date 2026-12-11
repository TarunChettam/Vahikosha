import { useRef, useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Badge, Banner, Button, CopyButton, Dialog, EmptyState, Field, formatDateTime, Loading, Select } from "../../../ui/kit";
import { Qr } from "../../../ui/Qr";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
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
  const [acting, setActing] = useState<{ a: Attachment; action: "approve" | "reject" | "revoke" | "reactivate" | "allow-in" | "detach" | "delete" } | null>(null);
  // Other companies to approve the device in too (approve and allow-in); all ticked at first.
  const [also, setAlso] = useState<string[]>([]);
  const [msg, setMsg] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  // After an action the row's button may be gone, so focus moves to the result message.
  const msgRef = useRef<HTMLDivElement>(null);
  const canApprove = s.can("devices", "approve");
  const canManage = s.can("devices", "manage");

  if (list.error) return <Banner tone="danger">{list.error}</Banner>;
  if (!list.data) return <Loading />;
  const rows = list.data.attachments;

  async function act() {
    if (!acting || busy) return;
    setBusy(true);
    try {
      const many = acting.action === "approve" || acting.action === "allow-in";
      await bridge.api("POST", s.ws(`/devices/attachments/${acting.a.attachment_id}/${acting.action}`), { version: acting.a.version, ...(many && also.length ? { workspace_ids: also } : {}) });
      const where = many && also.length ? ` Also approved in ${also.length} more ${also.length === 1 ? "company" : "companies"}.` : "";
      setMsg({ tone: "success", text: `${acting.a.device.name}: ${acting.action === "approve" ? "approved" : acting.action === "reject" ? "rejected" : acting.action === "revoke" ? "access removed, and signed out now" : acting.action === "detach" ? "detached, and signed out now" : acting.action === "delete" ? "deleted from the list" : acting.action === "allow-in" ? "allowed" : "approved again"}.${where}` });
    } catch (err) {
      const be = err as BridgeError;
      setMsg({ tone: "danger", text: be.code === "conflict" ? "This device changed meanwhile. The list has been refreshed; try again." : be.message });
    }
    setBusy(false);
    setActing(null);
    await list.reload();
    onChanged();
    msgRef.current?.focus();
  }

  const allowable = (a: Attachment) => (a.companies ?? []).filter((c) => c.status !== "active" && c.can_allow);
  const open = (a: Attachment, action: NonNullable<typeof acting>["action"]) => {
    setAlso(action === "approve" || action === "allow-in" ? allowable(a).map((c) => c.id) : []);
    setActing({ a, action });
  };
  const hasOthers = rows.some((a) => (a.companies ?? []).length > 0);

  return (
    <div className="form">
      <div className="toolbar">
        <p className="muted">Only approved devices can sign in. Check the device number with the person before approving.</p>
        {s.can("devices", "assign") ? <Button variant="primary" icon="qr-code" onClick={() => setPairing(true)}>Pair a device</Button> : null}
      </div>
      <div ref={msgRef} tabIndex={-1} className="focus-target">{msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}</div>
      {rows.length === 0 ? (
        <EmptyState icon="devices" title="No devices yet" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr><th>Device</th><th>Person</th><th>Status</th>{hasOthers ? <th>Other companies</th> : null}<th>Requested</th><th>Last seen</th><th className="actions"><span className="sr-only">Actions</span></th></tr>
            </thead>
            <tbody>
              {rows.map((a) => {
                const st = STATUS[a.status] ?? { label: a.status, tone: "neutral" as const };
                return (
                  <tr key={a.attachment_id}>
                    <td>
                      <div className="cell-main">{a.device.name}</div>
                      <div className="cell-sub">{a.device.platform === "android" ? "Android phone" : a.device.platform === "browser" ? "Web browser" : "Windows PC"}{a.device.app_version ? ` · app ${a.device.app_version}` : ""}{a.device.id === s.me.device_id ? " · this device" : ""}</div>
                    </td>
                    <td>{a.user.display_name}</td>
                    <td><Badge tone={st.tone}>{st.label}</Badge></td>
                    {hasOthers ? (
                      <td>
                        {(a.companies ?? []).length === 0 ? <span className="muted">None</span> : (a.companies ?? []).map((c) => (
                          <div key={c.id} className="cell-sub">{c.name}: {c.status === "active" ? "approved" : c.status === "pending" ? "waiting" : "not allowed"}</div>
                        ))}
                      </td>
                    ) : null}
                    <td>{formatDateTime(a.requested_at)}</td>
                    <td>{formatDateTime(a.device.last_seen_at)}</td>
                    <td className="actions">
                      {a.status === "pending" && canApprove ? (
                        <>
                          <Button size="sm" variant="ghost" icon="reject" aria-label={`Reject ${a.device.name}`} onClick={() => open(a, "reject")}>Reject</Button>
                          <Button size="sm" variant="primary" icon="approve" aria-label={`Approve ${a.device.name}`} onClick={() => open(a, "approve")}>Approve</Button>
                        </>
                      ) : null}
                      {a.status === "active" && canApprove && allowable(a).length ? (
                        <Button size="sm" variant="primary" icon="approve" onClick={() => open(a, "allow-in")}>Allow in all companies</Button>
                      ) : null}
                      {a.status === "active" && canManage && a.device.id !== s.me.device_id ? (
                        <Button size="sm" variant="danger" icon="lock" aria-label={`Remove access for ${a.device.name}`} onClick={() => open(a, "revoke")}>Remove access</Button>
                      ) : null}
                      {a.status === "active" && canManage && a.device.id !== s.me.device_id ? (
                        <Button size="sm" variant="ghost" icon="link-off" aria-label={`Detach ${a.device.name}`} onClick={() => open(a, "detach")}>Detach</Button>
                      ) : null}
                      {(a.status === "revoked" || a.status === "detached") && canApprove ? (
                        <Button size="sm" variant="ghost" icon="approve" aria-label={`Approve ${a.device.name} again`} onClick={() => open(a, "reactivate")}>Approve again</Button>
                      ) : null}
                      {canManage && a.device.id !== s.me.device_id ? (
                        <Button size="sm" variant="danger" icon="delete" aria-label={`Delete ${a.device.name}`} onClick={() => open(a, "delete")}>Delete</Button>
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
        title={acting ? { approve: "Approve this device?", reject: "Reject this device?", revoke: "Remove access?", reactivate: "Approve again?", "allow-in": "Allow in other companies?", detach: "Detach this device?", delete: "Delete this device?" }[acting.action] : ""}
        onClose={() => setActing(null)}
        footer={<><Button onClick={() => setActing(null)}>Cancel</Button><Button variant={acting && ["revoke", "reject", "detach", "delete"].includes(acting.action) ? "danger" : "primary"} busy={busy} onClick={act}>{acting ? { approve: "Approve", reject: "Reject", revoke: "Remove access", reactivate: "Approve again", "allow-in": "Allow", detach: "Detach", delete: "Delete" }[acting.action] : ""}</Button></>}
      >
        {acting ? (
          <p>
            <strong>{acting.a.device.name}</strong> for {acting.a.user.display_name}.{" "}
            {acting.action === "approve" ? "Ask them to read out the device number on their screen and make sure it was them who asked." : acting.action === "revoke" ? "They are signed out on that device at once, and it is marked as not safe. " : acting.action === "detach" ? "They are signed out on that device at once. It stays on this list, and you can press Approve again later without a new code. " : acting.action === "delete" ? "It is signed out if still connected, and taken off this list. Its history stays in the audit log. To use it again, you must pair it with a new code. " : acting.action === "reactivate" ? "They can sign in on this device again. " : ""}
          </p>
        ) : null}
        {acting && (acting.action === "approve" || acting.action === "allow-in") && allowable(acting.a).length ? (
          <fieldset className="field">
            <legend>Also approve it in</legend>
            {allowable(acting.a).map((c) => (
              <label key={c.id} className="check">
                <input type="checkbox" checked={also.includes(c.id)} onChange={(e) => setAlso((x) => (e.target.checked ? [...x, c.id] : x.filter((y) => y !== c.id)))} /> {c.name}
              </label>
            ))}
            <p className="muted">All companies together needs the device in every company.</p>
          </fieldset>
        ) : null}
      </Dialog>
    </div>
  );
}

type Code = { code: string; expires_at: number };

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
  const link = code ? `${window.location.origin}/#pair=${code.code}` : "";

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
            <p><strong>Phone:</strong> scan this with the camera. It opens Vahikosha with the code filled in.</p>
            <Qr text={link} label={`Pairing link for ${who?.display_name ?? "this person"}`} />
            <CopyButton text={link} label="Copy pairing link" />
          </div>
          <div style={{ display: "grid", gap: 12 }}>
            <p><strong>Laptop or PC:</strong> open <span className="mono">{window.location.host}</span> in the browser, choose “Connect this device” and enter:</p>
            <dl className="kv">
              <dt>Pairing code</dt><dd className="mono" style={{ fontSize: 20, letterSpacing: "0.1em" }}>{code.code}</dd>
              <dt>For</dt><dd>{who?.display_name}</dd>
              <dt>Expires</dt><dd>{formatDateTime(code.expires_at)}</dd>
            </dl>
            <Banner tone="info">Give the code to them in person or on a call you trust. Anyone with it can ask to connect, but cannot sign in until you approve the device.</Banner>
          </div>
        </div>
      )}
    </Dialog>
  );
}

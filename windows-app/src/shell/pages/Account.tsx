import { FormEvent, useEffect, useState } from "react";
import { bridge, BridgeError, Status } from "../../bridge";
import { Badge, Banner, Button, Card, Dialog, Field, PageHeader, PasswordInput } from "../../ui/kit";
import { passwordError } from "../../validate";
import { useSession } from "../session";

export function Account({ onForget }: { onForget: () => void }) {
  const s = useSession();
  const u = s.me.user;
  const [status, setStatus] = useState<Status | null>(null);
  const [cur, setCur] = useState("");
  const [pw, setPw] = useState("");
  const [confirm, setConfirm] = useState("");
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const [confirmForget, setConfirmForget] = useState(false);

  useEffect(() => {
    bridge.status().then(setStatus).catch(() => undefined);
  }, []);

  async function changePassword(e: FormEvent) {
    e.preventDefault();
    const errs = { cur: cur ? null : "Enter your current password.", pw: passwordError(pw), confirm: pw === confirm ? null : "The two passwords do not match." };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setMsg(null);
    try {
      await bridge.api("POST", "/auth/password", { current_password: cur, new_password: pw });
      setCur("");
      setPw("");
      setConfirm("");
      setMsg({ tone: "success", text: "Password changed. Other PCs and phones signed in as you have been signed out." });
    } catch (err) {
      const be = err as BridgeError;
      setMsg({ tone: "danger", text: be.code === "invalid_credentials" ? "Your current password is wrong." : be.message });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="page">
      <PageHeader title="Account Management" subtitle="Your sign-in details and this PC." />
      <div className="grid-cards" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(360px, 1fr))" }}>
        <Card title="You">
          <dl className="kv">
            <dt>Name</dt><dd>{u.display_name}</dd>
            <dt>User ID</dt><dd className="mono">{u.login_id}</dd>
            <dt>Role</dt><dd>{s.workspace.role_name}</dd>
            <dt>Email</dt><dd>{u.email ?? "—"}</dd>
            <dt>Mobile</dt><dd>{u.mobile ?? "—"}</dd>
            <dt>App code</dt><dd>{u.app_code_enabled ? <Badge tone="success">On</Badge> : <Badge>Not used for your role</Badge>}</dd>
          </dl>
        </Card>
        <Card title="This PC">
          <dl className="kv">
            <dt>Device number</dt><dd className="mono">{status?.device_short_id ?? "—"}</dd>
            <dt>Office server</dt><dd className="mono">{status?.link?.endpoint.base_url ?? "—"}</dd>
            <dt>Connection</dt><dd>{status?.link?.endpoint.cert_sha256 ? "Encrypted, security check pinned" : "This PC is the office server"}</dd>
          </dl>
          <div className="toolbar" style={{ marginTop: 16 }}>
            <Button icon="logout" onClick={s.signOut}>Sign out</Button>
            <Button variant="danger" onClick={() => setConfirmForget(true)}>Disconnect this PC</Button>
          </div>
        </Card>
      </div>
      <Card title="Change password">
        <form className="form" onSubmit={changePassword} noValidate style={{ maxWidth: 480 }}>
          {msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}
          <Field label="Current password" error={errors.cur}>
            {(p) => <PasswordInput {...p} value={cur} onChange={(e) => setCur(e.target.value)} autoComplete="current-password" />}
          </Field>
          <Field label="New password" error={errors.pw} hint="At least 10 characters.">
            {(p) => <PasswordInput {...p} value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" />}
          </Field>
          <Field label="Type the new password again" error={errors.confirm}>
            {(p) => <PasswordInput {...p} value={confirm} onChange={(e) => setConfirm(e.target.value)} autoComplete="new-password" />}
          </Field>
          <div><Button type="submit" variant="primary" busy={busy}>Change password</Button></div>
        </form>
      </Card>
      <Dialog
        open={confirmForget}
        title="Disconnect this PC?"
        size="sm"
        onClose={() => setConfirmForget(false)}
        footer={
          <>
            <Button onClick={() => setConfirmForget(false)}>Cancel</Button>
            <Button variant="danger" onClick={onForget}>Disconnect</Button>
          </>
        }
      >
        <p>You will be signed out and this PC will forget the office server. To use it again you need a new pairing code and the Owner’s approval. No business data is deleted.</p>
      </Dialog>
    </div>
  );
}

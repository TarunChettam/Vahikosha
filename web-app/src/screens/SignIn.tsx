import { FormEvent, useEffect, useRef, useState } from "react";
import { bridge, BridgeError, LoginOutcome, Status } from "../bridge";
import { Banner, Button, Dialog, Field, PasswordInput, TextInput } from "../ui/kit";
import { passwordError } from "../validate";
import { Welcome } from "./Welcome";

const MESSAGES: Record<string, string> = {
  invalid_credentials: "The user ID or password is wrong.",
  locked: "Too many wrong attempts. Wait 15 minutes, or ask your Owner to unlock your account.",
  device_not_recognised: "Vahikosha does not recognise this device. Connect it again with a new pairing code.",
  device_revoked: "Access from this device has been removed by your Owner.",
  device_not_attached: "This device is not approved for your user ID. Ask your Owner for a pairing code for you.",
  app_code_invalid: "That app code is wrong or already used. Wait for the next code and try again.",
  challenge_expired: "The sign-in took too long. Please try again.",
  network: "Cannot reach Vahikosha. Check your internet connection.",
};

export function SignIn({ status, onSignedIn, onPending, onForget, onOffline }: { status: Status; onSignedIn: (o: LoginOutcome, loginId: string, password: string) => void; onPending: () => void; onForget: () => void; onOffline?: () => void }) {
  const [loginId, setLoginId] = useState(status.link?.last_login_id ?? "");
  const [password, setPassword] = useState("");
  const [appCode, setAppCode] = useState("");
  const [needCode, setNeedCode] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ code: string; message: string } | null>(null);
  const [confirmForget, setConfirmForget] = useState(false);
  const codeRef = useRef<HTMLInputElement>(null);
  const pwRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (needCode) codeRef.current?.focus();
  }, [needCode]);
  useEffect(() => {
    if (status.link?.last_login_id) pwRef.current?.focus();
  }, [status.link?.last_login_id]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!loginId.trim() || !password) {
      setError({ code: "missing", message: "Enter your user ID and password." });
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const out = await bridge.signIn(loginId.trim(), password, needCode ? appCode : null);
      onSignedIn(out, loginId.trim(), password);
    } catch (err) {
      const be = err as BridgeError;
      if (be.code === "device_pending") return onPending();
      if (be.code === "app_code_required") {
        setNeedCode(true);
        return;
      }
      if (be.code === "app_code_invalid") setAppCode("");
      setError({ code: be.code, message: MESSAGES[be.code] ?? be.message });
    } finally {
      setBusy(false);
    }
  }

  return (
    <Welcome>
      <form className="panel" onSubmit={submit} noValidate>
        <div className="panel-head">
          <h1>Sign in</h1>
          <p>
            {status.link?.workspace_name ? <>to <strong>{status.link.workspace_name}</strong> · </> : null}
            this device is <span className="mono">{status.device_short_id}</span>
          </p>
        </div>
        {error ? <Banner tone="danger">{error.message}</Banner> : null}
        <Field label="User ID">
          {(p) => <TextInput {...p} value={loginId} onChange={(e) => setLoginId(e.target.value)} autoComplete="username" spellCheck={false} autoFocus={!loginId} />}
        </Field>
        <Field label="Password">
          {(p) => <PasswordInput {...p} ref={pwRef} value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="current-password" />}
        </Field>
        {needCode ? (
          <Field label="App code" hint="The 6-digit code for Vahikosha in your authenticator app." error={error?.code === "app_code_invalid" ? "Wrong or already used." : null}>
            {(p) => (
              <TextInput
                {...p}
                ref={codeRef}
                className="input code-input"
                value={appCode}
                onChange={(e) => setAppCode(e.target.value.replace(/\D/g, "").slice(0, 6))}
                inputMode="numeric"
                autoComplete="one-time-code"
              />
            )}
          </Field>
        ) : null}
        {onOffline && error?.code === "network" ? (
          <Banner tone="info" title="No connection" action={<Button size="sm" icon="offline" onClick={onOffline}>Work offline</Button>}>
            You can still write receipts, notes, orders and return requests for your parties, and look up products and prices, on this phone. What you write is sent when you are back online.
          </Banner>
        ) : null}
        <div className="panel-actions">
          <Button variant="ghost" onClick={() => setConfirmForget(true)}>Disconnect this device</Button>
          <Button type="submit" variant="primary" busy={busy} icon="lock">Sign in</Button>
        </div>
      </form>
      <Dialog
        open={confirmForget}
        title="Disconnect this device?"
        size="sm"
        onClose={() => setConfirmForget(false)}
        footer={
          <>
            <Button onClick={() => setConfirmForget(false)}>Cancel</Button>
            <Button variant="danger" onClick={onForget}>Disconnect</Button>
          </>
        }
      >
        <p>This device will forget its Vahikosha key. To use it again you will need a new pairing code and the Owner’s approval. No business data is deleted.</p>
      </Dialog>
    </Welcome>
  );
}

export function PairWait({ status, onCheck, onForget }: { status: Status; onCheck: () => void; onForget: () => void }) {
  return (
    <Welcome>
      <div className="panel">
        <div className="panel-head">
          <h1>Waiting for approval</h1>
          <p>Your Owner must approve this device before anyone can sign in on it.</p>
        </div>
        <Banner tone="info" title="Ask your Owner to approve this device">
          In Vahikosha: Administration › Devices. They should check that the device number matches.
        </Banner>
        <dl className="kv">
          <dt>Device number</dt>
          <dd className="mono">{status.device_short_id}</dd>
          <dt>Business</dt>
          <dd>{status.link?.workspace_name ?? "—"}</dd>
        </dl>
        <div className="panel-actions">
          <Button variant="ghost" onClick={onForget}>Start again</Button>
          <Button variant="primary" icon="refresh" onClick={onCheck}>I have been approved, sign in</Button>
        </div>
      </div>
    </Welcome>
  );
}

export function ChangePassword({ currentPassword, onDone }: { currentPassword: string; onDone: () => void }) {
  const [pw, setPw] = useState("");
  const [confirm, setConfirm] = useState("");
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(e: FormEvent) {
    e.preventDefault();
    const errs = {
      pw: passwordError(pw) ?? (pw === currentPassword ? "Choose a password different from the temporary one." : null),
      confirm: pw === confirm ? null : "The two passwords do not match.",
    };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", "/auth/password", { current_password: currentPassword, new_password: pw });
      onDone();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Welcome>
      <form className="panel" onSubmit={submit} noValidate>
        <div className="panel-head">
          <h1>Choose your own password</h1>
          <p>You signed in with a temporary password. Choose one only you know.</p>
        </div>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="New password" error={errors.pw} hint="At least 10 characters.">
          {(p) => <PasswordInput {...p} value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" autoFocus />}
        </Field>
        <Field label="Type it again" error={errors.confirm}>
          {(p) => <PasswordInput {...p} value={confirm} onChange={(e) => setConfirm(e.target.value)} autoComplete="new-password" />}
        </Field>
        <div className="panel-actions">
          <span />
          <Button type="submit" variant="primary" busy={busy} icon="approve">
            Save password
          </Button>
        </div>
      </form>
    </Welcome>
  );
}

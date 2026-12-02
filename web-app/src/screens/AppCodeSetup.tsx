import { FormEvent, useEffect, useState } from "react";
import { bridge } from "../bridge";
import { Banner, Button, CopyButton, Field, Loading, TextInput } from "../ui/kit";
import { Qr } from "../ui/Qr";
import { Welcome } from "./Welcome";

/** Owners and Administrators add an authenticator app before they can do anything else. */
export function AppCodeSetup({ onDone, onSignOut }: { onDone: () => void; onSignOut: () => void }) {
  const [secret, setSecret] = useState<{ secret_base32: string; otpauth_url: string } | null>(null);
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    bridge
      .api<{ secret_base32: string; otpauth_url: string }>("POST", "/auth/app-code/setup", {})
      .then(setSecret)
      .catch((e) => setError((e as Error).message));
  }, []);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (code.length !== 6) {
      setError("Enter the 6-digit code your app shows for Vahikosha.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", "/auth/app-code/confirm", { app_code: code });
      onDone();
    } catch (err) {
      setCode("");
      setError("That code did not match. Check the time on your phone is set automatically, wait for a new code and try again.");
      void err;
    } finally {
      setBusy(false);
    }
  }

  const grouped = secret?.secret_base32.match(/.{1,4}/g)?.join(" ") ?? "";

  return (
    <Welcome>
      <form className="panel panel-wide" onSubmit={submit} noValidate>
        <div className="panel-head">
          <h1>Set up your app code</h1>
          <p>As Owner or Administrator you sign in with your password and a 6-digit code from an authenticator app on your phone. This keeps the business safe even if someone learns your password.</p>
        </div>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        {!secret ? (
          <Loading label="Preparing your app code" />
        ) : (
          <div className="form-row" style={{ alignItems: "start" }}>
            <div style={{ display: "grid", gap: 12, justifyItems: "start" }}>
              <p><strong>1.</strong> Open Google Authenticator, Microsoft Authenticator or a similar app and scan this code.</p>
              <Qr text={secret.otpauth_url} label="QR code to add Vahikosha to your authenticator app" />
            </div>
            <div style={{ display: "grid", gap: 12 }}>
              <p>Cannot scan? Choose “enter a setup key” in the app and type:</p>
              <p className="fingerprint">{grouped}</p>
              <div><CopyButton text={secret.secret_base32} label="Copy key" /></div>
              <p><strong>2.</strong> Type the 6-digit code the app now shows.</p>
              <Field label="App code">
                {(p) => (
                  <TextInput
                    {...p}
                    className="input code-input"
                    value={code}
                    onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 6))}
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    autoFocus
                  />
                )}
              </Field>
            </div>
          </div>
        )}
        <div className="panel-actions">
          <Button variant="ghost" icon="logout" onClick={onSignOut}>Sign out</Button>
          <Button type="submit" variant="primary" busy={busy} disabled={!secret}>Turn on app code</Button>
        </div>
      </form>
    </Welcome>
  );
}

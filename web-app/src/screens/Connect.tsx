import { FormEvent, useEffect, useState } from "react";
import { bridge, BridgeError, Status } from "../bridge";
import { Banner, Button, Field, Icon, TextInput } from "../ui/kit";
import { Welcome } from "./Welcome";

/** A pairing code passed in the link from the Owner's QR code: https://app.vahikosha.in/#pair=ABCDE-12345 */
function codeFromLink(): string {
  const m = /[#&]pair=([A-Za-z0-9-]{10,11})/.exec(window.location.hash);
  return m ? m[1]!.toUpperCase() : "";
}

export function Connect({ status, onSetup, onPaired }: { status: Status; onSetup: (needsCode: boolean) => void; onPaired: () => void }) {
  const [code, setCode] = useState(codeFromLink);
  const [name, setName] = useState(status.suggested_device_name);
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [fresh, setFresh] = useState<null | { online: boolean }>(null);

  // A brand-new server offers first-run setup instead.
  useEffect(() => {
    bridge
      .probe()
      .then((h) => (!h.setup_complete ? setFresh({ online: h.online }) : null))
      .catch(() => undefined);
  }, []);

  async function submit(e: FormEvent) {
    e.preventDefault();
    const errs: Record<string, string> = {};
    if (code.replace(/[^a-z0-9]/gi, "").length !== 10) errs.code = "The pairing code has 10 letters and digits.";
    if (!name.trim()) errs.name = "Give this device a name, for example “Accounts laptop”.";
    setErrors(errs);
    setError(null);
    if (Object.keys(errs).length) return;
    setBusy(true);
    try {
      await bridge.pairDevice(code, name.trim());
      if (window.location.hash) history.replaceState(null, "", window.location.pathname);
      onPaired();
    } catch (err) {
      const be = err as BridgeError;
      setError(be.code === "invalid_pairing_code" ? "That pairing code is wrong, used or expired. Ask for a new one." : be.message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Welcome>
      <form className="panel" onSubmit={submit} noValidate>
        <div className="panel-head">
          <h1>Connect this device</h1>
          <p>Ask your Owner or Administrator for a pairing code (Administration › Devices › Pair a device). The Owner then approves this device once.</p>
        </div>
        {fresh ? (
          <Banner tone="info" title="This Vahikosha is not set up yet">
            <p>If you are the Owner, set up your business now.</p>
            <Button variant="primary" onClick={() => onSetup(fresh.online)}>Set up Vahikosha</Button>
          </Banner>
        ) : null}
        {error ? <Banner tone="danger" title="Could not connect">{error}</Banner> : null}
        <Field label="Pairing code" required error={errors.code} hint="10 letters and digits. It works once and expires in 10 minutes.">
          {(p) => <TextInput {...p} className="input code-input" value={code} onChange={(e) => setCode(e.target.value.toUpperCase())} autoComplete="off" spellCheck={false} maxLength={11} autoFocus />}
        </Field>
        <Field label="Name for this device" required error={errors.name}>
          {(p) => <TextInput {...p} value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />}
        </Field>
        <p className="muted">
          <Icon name="lock" size={16} /> This device’s number is <span className="mono">{status.device_short_id}</span>. Your Owner sees it when approving.
        </p>
        <div className="panel-actions">
          <span />
          <Button type="submit" variant="primary" busy={busy}>Connect</Button>
        </div>
      </form>
    </Welcome>
  );
}

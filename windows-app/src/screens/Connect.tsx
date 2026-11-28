import { FormEvent, useState } from "react";
import { bridge, BridgeError, Endpoint, Health, Status } from "../bridge";
import { Banner, Button, Field, Icon, TextInput } from "../ui/kit";
import { normaliseFingerprint, parsePairingQr } from "../validate";
import { Welcome } from "./Welcome";

type Mode = "choose" | "pair" | "pair-local";

export function Connect({ status, onSetup, onPaired }: { status: Status; onSetup: () => void; onPaired: () => void }) {
  const [mode, setMode] = useState<Mode>("choose");
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function thisIsOfficePc() {
    setChecking(true);
    setError(null);
    try {
      const h = await bridge.probe(null);
      if (!h.setup_complete) onSetup();
      else setMode("pair-local");
    } catch (e) {
      setError(
        e instanceof BridgeError && e.code === "network"
          ? "Vahikosha Server is not running on this PC. Install it from the Vahikosha setup file, or start the “Vahikosha Server” service, then try again."
          : (e as Error).message,
      );
    } finally {
      setChecking(false);
    }
  }

  if (mode !== "choose") {
    return (
      <Welcome>
        <PairForm
          status={status}
          local={mode === "pair-local"}
          onBack={() => setMode("choose")}
          onPaired={onPaired}
        />
      </Welcome>
    );
  }

  return (
    <Welcome>
      <div className="panel">
        <div className="panel-head">
          <h1>Connect this PC</h1>
          <p>Vahikosha keeps your data on one office PC. Every other PC and phone connects to it.</p>
        </div>
        {error ? <Banner tone="danger" title="Cannot find the server">{error}</Banner> : null}
        <div className="choice-list">
          <button type="button" className="choice" onClick={thisIsOfficePc} disabled={checking}>
            <span className="choice-icon"><Icon name="server" size={24} /></span>
            <span>
              <span className="choice-title">This is the office PC</span>
              <br />
              <span className="choice-text">Vahikosha Server is installed here. Set up your business, or link this PC to it.</span>
            </span>
            {checking ? <span className="spinner" aria-label="Checking" /> : <Icon name="forward" size={20} />}
          </button>
          <button type="button" className="choice" onClick={() => setMode("pair")}>
            <span className="choice-icon"><Icon name="computer" size={24} /></span>
            <span>
              <span className="choice-title">Connect to the office PC</span>
              <br />
              <span className="choice-text">Use the pairing details your Owner or Administrator gave you.</span>
            </span>
            <Icon name="forward" size={20} />
          </button>
        </div>
        <p className="muted">
          This PC’s device number is <span className="mono">{status.device_short_id}</span>. Your Owner will see it when approving this PC.
        </p>
      </div>
    </Welcome>
  );
}

function PairForm({ status, local, onBack, onPaired }: { status: Status; local: boolean; onBack: () => void; onPaired: () => void }) {
  const [details, setDetails] = useState("");
  const [host, setHost] = useState("");
  const [fp, setFp] = useState("");
  const [code, setCode] = useState("");
  const [name, setName] = useState(status.suggested_device_name);
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [checked, setChecked] = useState<Health | null>(null);

  function pasteDetails(text: string) {
    setDetails(text);
    const qr = parsePairingQr(text);
    if (qr) {
      setCode(qr.code);
      setFp(qr.cert_sha256);
      if (qr.hosts[0]) setHost(qr.port === 8471 ? qr.hosts[0] : `${qr.hosts[0]}:${qr.port}`);
    }
  }

  function endpoint(): Endpoint | null {
    if (local) return { base_url: "http://127.0.0.1:8470", cert_sha256: null };
    const f = normaliseFingerprint(fp);
    const h = host.trim();
    if (!f || !h) return null;
    const [hostname, port] = h.includes(":") && !h.includes("]") ? h.split(":") : [h, "8471"];
    return { base_url: `https://${hostname}:${port}`, cert_sha256: f };
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    const errs: Record<string, string> = {};
    if (!local && !host.trim()) errs.host = "Enter the office PC’s address, for example 192.168.1.20.";
    if (!local && !normaliseFingerprint(fp)) errs.fp = "The security check number has 64 letters and digits. Copy it exactly from the Owner’s screen.";
    if (code.replace(/[^a-z0-9]/gi, "").length !== 10) errs.code = "The pairing code has 10 letters and digits.";
    if (!name.trim()) errs.name = "Give this PC a name, for example “Accounts PC”.";
    setErrors(errs);
    setError(null);
    if (Object.keys(errs).length) return;
    const ep = endpoint()!;
    setBusy(true);
    try {
      setChecked(await bridge.probe(ep));
      await bridge.pairDevice(ep, code, name.trim());
      onPaired();
    } catch (err) {
      const be = err as BridgeError;
      setError(
        be.code === "certificate_mismatch"
          ? "The server at that address did not show the expected security check number. Do not continue. Check the address, and ask your Owner to confirm the number on the office PC."
          : be.code === "invalid_pairing_code"
            ? "That pairing code is wrong, used or expired. Ask for a new one."
            : be.message,
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="panel" onSubmit={submit} noValidate>
      <div className="panel-head">
        <h1>{local ? "Link this office PC" : "Connect to the office PC"}</h1>
        <p>
          {local
            ? "Vahikosha is already set up on this PC. Ask the Owner for a pairing code for you, from Administration › Devices."
            : "Ask your Owner or Administrator to open Administration › Devices › Pair a device. They will see the details below."}
        </p>
      </div>
      {error ? <Banner tone="danger" title="Could not connect">{error}</Banner> : null}
      {checked && !error ? <Banner tone="success" title="Server found">Security check passed.</Banner> : null}
      {!local ? (
        <>
          <Field label="Pairing details" hint="If you were sent the pairing details as text, paste them here and the boxes below fill in.">
            {(p) => <textarea {...p} className="input" rows={2} value={details} onChange={(e) => pasteDetails(e.target.value)} style={{ paddingTop: 8, minHeight: 56 }} />}
          </Field>
          <Field label="Office PC address" required error={errors.host} hint="Shown on the Owner’s pairing screen, for example 192.168.1.20.">
            {(p) => <TextInput {...p} value={host} onChange={(e) => setHost(e.target.value)} autoComplete="off" spellCheck={false} />}
          </Field>
          <Field label="Security check number" required error={errors.fp} hint="Proves you are talking to your own office PC and not a look-alike on the network.">
            {(p) => <TextInput {...p} className="input mono" value={fp} onChange={(e) => setFp(e.target.value)} autoComplete="off" spellCheck={false} />}
          </Field>
        </>
      ) : null}
      <Field label="Pairing code" required error={errors.code} hint="10 letters and digits. It works once and expires in 10 minutes.">
        {(p) => <TextInput {...p} className="input code-input" value={code} onChange={(e) => setCode(e.target.value.toUpperCase())} autoComplete="off" spellCheck={false} maxLength={11} />}
      </Field>
      <Field label="Name for this PC" required error={errors.name}>
        {(p) => <TextInput {...p} value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />}
      </Field>
      <div className="panel-actions">
        <Button variant="ghost" icon="back" onClick={onBack}>Back</Button>
        <Button type="submit" variant="primary" busy={busy}>Connect</Button>
      </div>
    </form>
  );
}

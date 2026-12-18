// Purchases settings, for the Owner: bill reading on or off, the reading key (only its last four
// characters are ever shown back), the model, and the usual godown of each company. The server
// refuses anyone else (owner_only) and never sends the key back.

import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Card, Field, Loading, PasswordInput, Select, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { explain } from "./logic";
import { DEFAULT_MODEL, keyProblem, settingsBody, type SettingsForm } from "./settingsRules";
import type { Settings as SettingsT } from "./types";

export function PurchaseSettings() {
  const s = useSession();
  const cfg = useLoad<SettingsT>(s.ws("/purchases/settings"));
  const [form, setForm] = useState<SettingsForm | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  useEffect(() => {
    if (cfg.data) setForm({ reading_enabled: cfg.data.reading_enabled, model: cfg.data.model, key: "", clear_key: false, godowns: Object.fromEntries(cfg.data.default_godowns.map((g) => [g.workspace_id, g.godown ?? ""])) });
  }, [cfg.data]);

  if (cfg.error && !cfg.data) {
    return <Banner tone="danger" title="Could not load the settings" action={<Button size="sm" icon="refresh" onClick={() => void cfg.reload()}>Try again</Button>}>{cfg.error}</Banner>;
  }
  if (!cfg.data || !form) return <Loading label="Loading settings" />;
  const d = cfg.data;
  const ro = !d.can_change;
  const body = settingsBody(d, form);
  const problem = form.key ? keyProblem(form.key) : null;

  async function save() {
    if (!body) return;
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      cfg.setData(await bridge.api<SettingsT>("PUT", s.ws("/purchases/settings"), body));
      setDone("Saved.");
    } catch (e) {
      setError(explain(e).text);
    } finally {
      setBusy(false);
    }
  }

  const keyText = d.key_set ? `Key ending ••••${d.key_last4 ?? ""}` : "No key saved";
  return (
    <div className="stack pb-settings">
      {ro ? <Banner tone="info">Only the Owner can change these settings.</Banner> : null}
      <Card title="Reading bills">
        <div className="form">
          <p className="muted">When on, bill pages are sent to Anthropic's Claude to be read. Typing it yourself works without this. A QR code on an e-invoice photo is read on your own Vahikosha server either way.</p>
          <label className="check">
            <input type="checkbox" checked={form.reading_enabled} disabled={ro || (!d.key_set && !form.key) || form.clear_key} onChange={(e) => setForm({ ...form, reading_enabled: e.target.checked })} />
            <span>Read bills with Claude{!d.key_set && !form.key ? " (save a key first)" : ""}</span>
          </label>
          <div className="pb-key">
            <p className="cell-main">{form.clear_key ? "The key will be cleared when you save (reading turns off)." : keyText}</p>
            {!ro && d.key_set && !form.clear_key ? <Button size="sm" variant="ghost" onClick={() => setForm({ ...form, clear_key: true, key: "", reading_enabled: false })}>Clear key</Button> : null}
            {!ro && form.clear_key ? <Button size="sm" variant="ghost" onClick={() => setForm({ ...form, clear_key: false, reading_enabled: d.reading_enabled })}>Keep the key</Button> : null}
          </div>
          {!ro && !form.clear_key ? (
            <Field label={d.key_set ? "Replace the key" : "Reading key"} error={problem} hint="Paste the API key from your Anthropic account. It is kept on your Vahikosha server and never shown again.">
              {(p) => <PasswordInput {...p} autoComplete="off" spellCheck={false} value={form.key} onChange={(e) => setForm({ ...form, key: e.target.value })} />}
            </Field>
          ) : null}
          <Field label="Model" hint={`Usually ${DEFAULT_MODEL}.`}>
            {(p) => <TextInput {...p} value={form.model} readOnly={ro} maxLength={100} spellCheck={false} onChange={(e) => setForm({ ...form, model: e.target.value })} />}
          </Field>
        </div>
      </Card>
      <Card title="Usual godown for goods">
        {d.default_godowns.length ? (
          <div className="form-row">
            {d.default_godowns.map((g) => (
              <Field key={g.workspace_id} label={g.company ?? "Company"} hint={g.godowns.length ? undefined : "Tally has no godowns for this company yet."}>
                {(p) => g.godowns.length ? (
                  <Select {...p} value={form.godowns[g.workspace_id] ?? ""} disabled={ro} onChange={(e) => setForm({ ...form, godowns: { ...form.godowns, [g.workspace_id]: e.target.value } })}>
                    <option value="">None</option>
                    {g.godowns.map((x) => <option key={x} value={x}>{x}</option>)}
                  </Select>
                ) : <TextInput {...p} value={form.godowns[g.workspace_id] ?? ""} readOnly={ro} maxLength={200} onChange={(e) => setForm({ ...form, godowns: { ...form.godowns, [g.workspace_id]: e.target.value } })} />}
              </Field>
            ))}
          </div>
        ) : <p className="muted">No company to set.</p>}
      </Card>
      {error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
      {done && !body ? <Banner tone="success">{done}</Banner> : null}
      {!ro ? (
        <div className="filters">
          <Button variant="primary" icon="approve" busy={busy} disabled={!body || !!problem} onClick={() => void save()}>Save settings</Button>
          {body ? <Button variant="ghost" disabled={busy} onClick={() => cfg.data && (cfg.setData({ ...cfg.data }), setError(null))}>Undo changes</Button> : null}
        </div>
      ) : null}
    </div>
  );
}

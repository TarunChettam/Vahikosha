import { FormEvent, useEffect, useState } from "react";
import { bridge, BridgeError } from "../../bridge";
import { Banner, Button, Card, Dialog, Field, Loading, PageHeader, Select, TextInput } from "../../ui/kit";
import { gstinError, MONTHS, panError, STATES, stateFromGstin } from "../../validate";
import { useSession } from "../session";
import { useLoad } from "../useLoad";

type Ws = { id: string; name: string; business_type: string | null; gstin: string | null; pan: string | null; state_code: string | null; financial_year_start_month: number; currency: string; version: number };

export function Business() {
  const s = useSession();
  const { data, error, reload } = useLoad<Ws>(s.ws(""));
  const [form, setForm] = useState<Ws | null>(null);
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ tone: "success" | "danger" | "warning"; text: string } | null>(null);
  const canEdit = s.can("business", "edit");

  useEffect(() => {
    if (data) setForm(data);
  }, [data]);

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!form) return;
    const errs = { name: form.name.trim() ? null : "Enter the business name.", gstin: gstinError(form.gstin ?? ""), pan: panError(form.pan ?? "") };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setMsg(null);
    try {
      await bridge.api("PATCH", s.ws(""), {
        version: form.version,
        name: form.name.trim(),
        business_type: form.business_type,
        gstin: form.gstin?.trim().toUpperCase() ?? "",
        pan: form.pan?.trim().toUpperCase() ?? "",
        state_code: form.state_code ?? "",
        financial_year_start_month: form.financial_year_start_month,
      });
      setMsg({ tone: "success", text: "Saved." });
      await reload();
      await s.refreshMe();
    } catch (err) {
      const be = err as BridgeError;
      setMsg(
        be.code === "conflict"
          ? { tone: "warning", text: "Someone else changed these details while you were editing. The latest details are now shown; make your change again." }
          : { tone: "danger", text: be.message },
      );
      if (be.code === "conflict") await reload();
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="page">
      <PageHeader title="Profile & Business" subtitle="Details used on documents, GST checks and the financial year." />
      {s.workspace.role_code === "owner" ? <Companies /> : null}
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {!form ? (
        <Loading />
      ) : (
        <Card title={`${s.workspace.name}: company details`}>
          <form className="form" onSubmit={save} noValidate style={{ maxWidth: 760 }}>
            {msg ? <Banner tone={msg.tone}>{msg.text}</Banner> : null}
            {!canEdit ? <Banner tone="info">You can view these details. Only people allowed to edit the business profile can change them.</Banner> : null}
            <fieldset disabled={!canEdit || busy} style={{ border: 0, padding: 0, margin: 0, display: "grid", gap: 16 }}>
              <Field label="Company name" required error={errors.name}>
                {(p) => <TextInput {...p} value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} maxLength={200} />}
              </Field>
              <div className="form-row">
                <Field label="GSTIN" error={errors.gstin}>
                  {(p) => (
                    <TextInput
                      {...p}
                      className="input mono"
                      maxLength={15}
                      value={form.gstin ?? ""}
                      onChange={(e) => {
                        const g = e.target.value.toUpperCase();
                        setForm({ ...form, gstin: g, state_code: stateFromGstin(g) ?? form.state_code });
                      }}
                    />
                  )}
                </Field>
                <Field label="PAN" error={errors.pan}>
                  {(p) => <TextInput {...p} className="input mono" maxLength={10} value={form.pan ?? ""} onChange={(e) => setForm({ ...form, pan: e.target.value.toUpperCase() })} />}
                </Field>
              </div>
              <div className="form-row">
                <Field label="State">
                  {(p) => (
                    <Select {...p} value={form.state_code ?? ""} onChange={(e) => setForm({ ...form, state_code: e.target.value || null })}>
                      <option value="">Not set</option>
                      {STATES.map(([c, n]) => (
                        <option key={c} value={c}>{c} · {n}</option>
                      ))}
                    </Select>
                  )}
                </Field>
                <Field label="Type of business">
                  {(p) => (
                    <Select {...p} value={form.business_type ?? "other"} onChange={(e) => setForm({ ...form, business_type: e.target.value })}>
                      <option value="trader">Trader</option>
                      <option value="distributor">Distributor or dealer</option>
                      <option value="manufacturer">Manufacturer</option>
                      <option value="service">Service business</option>
                      <option value="other">Other</option>
                    </Select>
                  )}
                </Field>
                <Field label="Financial year starts in">
                  {(p) => (
                    <Select {...p} value={form.financial_year_start_month} onChange={(e) => setForm({ ...form, financial_year_start_month: Number(e.target.value) })}>
                      {MONTHS.map((m, i) => (
                        <option key={m} value={i + 1}>{m}</option>
                      ))}
                    </Select>
                  )}
                </Field>
              </div>
            </fieldset>
            {canEdit ? (
              <div className="toolbar">
                <span className="muted">Currency: {form.currency}</span>
                <Button type="submit" variant="primary" busy={busy}>Save changes</Button>
              </div>
            ) : null}
          </form>
        </Card>
      )}
    </div>
  );
}

/** The Owner's companies, and "Add a company": each company has its own GSTIN, PAN and Tally
 *  company (Tarun, 3 Dec 2026: two GST companies plus Cash). */
function Companies() {
  const s = useSession();
  const [open, setOpen] = useState(false);
  const [made, setMade] = useState<{ id: string; name: string } | null>(null);
  return (
    <Card
      title="Your companies"
      actions={<Button icon="add" onClick={() => (setOpen(true), setMade(null))}>Add a company</Button>}
    >
      <p className="cell-sub">Each company has its own GSTIN, PAN, Tally company and people. All companies adds them up.</p>
      {made ? (
        <Banner tone="success" action={<Button size="sm" onClick={() => s.openCompany(made.id, "tally")}>Open {made.name}</Button>}>
          {made.name} is added. Open it to connect its Tally company and add its people.
        </Banner>
      ) : null}
      <ul className="company-list">
        {s.sameOrg.map((w) => (
          <li key={w.id}>
            <span className="cell-main">{w.name}</span>
            {w.id === s.workspaceId ? <span className="cell-sub">Open now</span> : <Button size="sm" variant="ghost" onClick={() => s.openCompany(w.id, "business")}>Open</Button>}
          </li>
        ))}
      </ul>
      <AddCompany open={open} onClose={() => setOpen(false)} onMade={(c) => (setMade(c), setOpen(false))} />
    </Card>
  );
}

function AddCompany({ open, onClose, onMade }: { open: boolean; onClose: () => void; onMade: (c: { id: string; name: string }) => void }) {
  const s = useSession();
  const blank = { name: "", gstin: "", pan: "", state: "", type: "trader", fy: 4 };
  const [f, setF] = useState(blank);
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    if (open) (setF(blank), setErrors({}), setErr(null));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  async function save() {
    const taken = s.sameOrg.some((w) => w.name.trim().toLowerCase() === f.name.trim().toLowerCase());
    const errs = {
      name: !f.name.trim() ? "Enter the company name as on its GST certificate." : taken ? "You already have a company with this name." : null,
      gstin: gstinError(f.gstin),
      pan: panError(f.pan),
    };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setErr(null);
    try {
      const g = f.gstin.trim().toUpperCase() || null;
      const out = await bridge.api<{ id: string; name: string }>("POST", "/workspaces", {
        name: f.name.trim(),
        business_type: f.type,
        gstin: g,
        pan: f.pan.trim().toUpperCase() || (g ? g.slice(2, 12) : null),
        state_code: f.state || (g ? g.slice(0, 2) : null),
        financial_year_start_month: f.fy,
      });
      await s.refreshMe();
      onMade(out);
    } catch (e) {
      setErr((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={open} title="Add a company" onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} onClick={() => void save()}>Add company</Button></>}>
      {err ? <Banner tone="danger">{err}</Banner> : null}
      <div className="form">
        <Field label="Company name" required error={errors.name}>
          {(p) => <TextInput {...p} value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} maxLength={200} autoFocus />}
        </Field>
        <div className="form-row">
          <Field label="GSTIN" error={errors.gstin} hint="Leave empty for a company without GST, such as Cash.">
            {(p) => (
              <TextInput {...p} className="input mono" maxLength={15} value={f.gstin}
                onChange={(e) => {
                  const g = e.target.value.toUpperCase();
                  const st = stateFromGstin(g);
                  setF({ ...f, gstin: g, state: st ?? f.state, pan: st && !f.pan ? g.slice(2, 12) : f.pan });
                }} />
            )}
          </Field>
          <Field label="PAN" error={errors.pan}>
            {(p) => <TextInput {...p} className="input mono" maxLength={10} value={f.pan} onChange={(e) => setF({ ...f, pan: e.target.value.toUpperCase() })} />}
          </Field>
        </div>
        <div className="form-row">
          <Field label="State">
            {(p) => (
              <Select {...p} value={f.state} onChange={(e) => setF({ ...f, state: e.target.value })}>
                <option value="">Choose a state</option>
                {STATES.map(([c, n]) => <option key={c} value={c}>{c} · {n}</option>)}
              </Select>
            )}
          </Field>
          <Field label="Type of business">
            {(p) => (
              <Select {...p} value={f.type} onChange={(e) => setF({ ...f, type: e.target.value })}>
                <option value="trader">Trader</option>
                <option value="distributor">Distributor or dealer</option>
                <option value="manufacturer">Manufacturer</option>
                <option value="service">Service business</option>
                <option value="other">Other</option>
              </Select>
            )}
          </Field>
        </div>
        <Field label="Financial year starts in">
          {(p) => (
            <Select {...p} value={f.fy} onChange={(e) => setF({ ...f, fy: Number(e.target.value) })}>
              {MONTHS.map((m, i) => <option key={m} value={i + 1}>{m}</option>)}
            </Select>
          )}
        </Field>
      </div>
    </Dialog>
  );
}

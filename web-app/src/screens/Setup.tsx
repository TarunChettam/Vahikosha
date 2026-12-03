import { FormEvent, useState } from "react";
import { bridge, Status } from "../bridge";
import { Banner, Button, CopyButton, Field, PasswordInput, Select, TextInput } from "../ui/kit";
import { gstinError, loginIdError, MONTHS, panError, passwordError, STATES, stateFromGstin } from "../validate";
import { Welcome } from "./Welcome";

type Business = { name: string; group: string; type: string; gstin: string; pan: string; state: string; fyMonth: number };
type Company = { name: string; gstin: string; pan: string; state: string; type: string };
type Owner = { name: string; loginId: string; password: string; confirm: string; email: string; mobile: string };

export function Setup({ status, needsCode, onDone, onBack }: { status: Status; needsCode: boolean; onDone: (loginId: string) => void; onBack: () => void }) {
  const [step, setStep] = useState<1 | 2 | 3>(1);
  const [biz, setBiz] = useState<Business>({ name: "", group: "", type: "trader", gstin: "", pan: "", state: "", fyMonth: 4 });
  const [owner, setOwner] = useState<Owner>({ name: "", loginId: "", password: "", confirm: "", email: "", mobile: "" });
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [recovery, setRecovery] = useState<string | null>(null);
  const [kept, setKept] = useState(false);
  const [setupCode, setSetupCode] = useState("");
  // More companies run by the same Owner, each with its own GSTIN and PAN (for example a second
  // GST company and a Cash book).
  const [more, setMore] = useState<Company[]>([]);
  const [view, setView] = useState<"together" | "separate">("together");
  const [moreErrors, setMoreErrors] = useState<Record<string, string | null>[]>([]);
  const setCo = (i: number, c: Partial<Company>) => setMore(more.map((m, j) => (j === i ? { ...m, ...c } : m)));

  function nextFromBusiness(e: FormEvent) {
    e.preventDefault();
    const errs = {
      setupCode: !needsCode || setupCode.replace(/[^a-z0-9]/gi, "").length === 10 ? null : "The setup code has 10 letters and digits. It is in the Vahikosha server's log.",
      name: biz.name.trim() ? null : "Enter your company name as it appears on its GST certificate.",
      group: /[,;]/.test(biz.group)
        ? "This looks like a list of companies. Type one name for the group, and add each company with \"Add another company\"."
        : more.length && !biz.group.trim()
          ? "Give your group of companies one name, for example Chittam Group."
          : null,
      gstin: gstinError(biz.gstin),
      pan: panError(biz.pan),
    };
    const names = [biz.name.trim().toLowerCase()];
    const mErrs = more.map((m) => {
      const n = m.name.trim().toLowerCase();
      const e = {
        name: !n ? "Enter this company's name, or remove it." : names.includes(n) ? "Two companies cannot have the same name." : null,
        gstin: gstinError(m.gstin),
        pan: panError(m.pan),
      };
      names.push(n);
      return e;
    });
    setErrors(errs);
    setMoreErrors(mErrs);
    if (!Object.values(errs).some(Boolean) && !mErrs.some((e) => Object.values(e).some(Boolean))) setStep(2);
  }

  async function createBusiness(e: FormEvent) {
    e.preventDefault();
    const errs = {
      ownerName: owner.name.trim() ? null : "Enter your name.",
      loginId: loginIdError(owner.loginId),
      password: passwordError(owner.password),
      confirm: owner.confirm === owner.password ? null : "The two passwords do not match.",
    };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setError(null);
    try {
      const gstin = biz.gstin.trim().toUpperCase() || null;
      const company = (c: Company) => {
        const g = c.gstin.trim().toUpperCase() || null;
        return {
          name: c.name.trim(),
          business_type: c.type,
          gstin: g,
          pan: c.pan.trim().toUpperCase() || (g ? g.slice(2, 12) : null),
          state_code: c.state || (g ? g.slice(0, 2) : null),
          financial_year_start_month: biz.fyMonth,
        };
      };
      const out = await bridge.runSetup({
        more_workspaces: more.map(company),
        companies_view: more.length ? view : undefined,
        organisation_name: biz.group.trim() || biz.name.trim(),
        server_name: null,
        workspace: {
          name: biz.name.trim(),
          business_type: biz.type,
          gstin,
          pan: biz.pan.trim().toUpperCase() || (gstin ? gstin.slice(2, 12) : null),
          state_code: biz.state || (gstin ? gstin.slice(0, 2) : null),
          financial_year_start_month: biz.fyMonth,
        },
        owner_login_id: owner.loginId.trim().toLowerCase(),
        owner_display_name: owner.name.trim(),
        owner_password: owner.password,
        owner_email: owner.email.trim() || null,
        owner_mobile: owner.mobile.trim() || null,
        device_name: status.suggested_device_name,
        setup_code: needsCode ? setupCode.trim() : null,
      });
      setRecovery(out.recovery_code);
      setStep(3);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Welcome>
      <div className="panel panel-wide">
        <ol className="steps" aria-label={`Step ${step} of 3`}>
          {[1, 2, 3].map((n) => (
            <li key={n} data-done={n <= step} />
          ))}
        </ol>

        {step === 1 ? (
          <form className="form" onSubmit={nextFromBusiness} noValidate>
            <div className="panel-head">
              <h1>Your business</h1>
              <p>Step 1 of 3. Add every company you run, each with its own GSTIN and PAN. You can change these, or add more companies, later.</p>
            </div>
            {needsCode ? (
              <Field label="Setup code" required error={errors.setupCode} hint="10 letters and digits, shown in the Vahikosha server's log when it first starts. It works once.">
                {(p) => <TextInput {...p} className="input code-input" value={setupCode} onChange={(e) => setSetupCode(e.target.value.toUpperCase())} autoFocus autoComplete="off" spellCheck={false} maxLength={11} />}
              </Field>
            ) : null}
            <Field
              label="Group name"
              error={errors.group}
              hint="One name for all your companies together, for example Chittam Group. Leave empty if you run only one company. Do not list the companies here."
            >
              {(p) => <TextInput {...p} value={biz.group} onChange={(e) => (setBiz({ ...biz, group: e.target.value }), setErrors({ ...errors, group: null }))} autoFocus={!needsCode} maxLength={200} placeholder="Chittam Group" />}
            </Field>
            <h2 className="setup-co-head">{more.length ? "Company 1" : "Your company"}</h2>
            <Field label="Company name" required error={errors.name} hint="As it appears on its GST certificate.">
              {(p) => <TextInput {...p} value={biz.name} onChange={(e) => setBiz({ ...biz, name: e.target.value })} maxLength={200} />}
            </Field>
            <div className="form-row">
              <Field label="GSTIN" error={errors.gstin} hint="Optional. Fills the state for you.">
                {(p) => (
                  <TextInput
                    {...p}
                    className="input mono"
                    value={biz.gstin}
                    maxLength={15}
                    onChange={(e) => {
                      const g = e.target.value.toUpperCase();
                      const st = stateFromGstin(g);
                      setBiz({ ...biz, gstin: g, state: st ?? biz.state, pan: st && !biz.pan ? g.slice(2, 12) : biz.pan });
                    }}
                  />
                )}
              </Field>
              <Field label="PAN" error={errors.pan}>
                {(p) => <TextInput {...p} className="input mono" value={biz.pan} maxLength={10} onChange={(e) => setBiz({ ...biz, pan: e.target.value.toUpperCase() })} />}
              </Field>
            </div>
            <div className="form-row">
              <Field label="State">
                {(p) => (
                  <Select {...p} value={biz.state} onChange={(e) => setBiz({ ...biz, state: e.target.value })}>
                    <option value="">Choose a state</option>
                    {STATES.map(([c, n]) => (
                      <option key={c} value={c}>{c} · {n}</option>
                    ))}
                  </Select>
                )}
              </Field>
              <Field label="Type of business">
                {(p) => (
                  <Select {...p} value={biz.type} onChange={(e) => setBiz({ ...biz, type: e.target.value })}>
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
                  <Select {...p} value={biz.fyMonth} onChange={(e) => setBiz({ ...biz, fyMonth: Number(e.target.value) })}>
                    {MONTHS.map((m, i) => (
                      <option key={m} value={i + 1}>{m}</option>
                    ))}
                  </Select>
                )}
              </Field>
            </div>
            {more.map((m, i) => (
              <fieldset key={i} className="setup-co">
                <div className="setup-co-top">
                  <h2 className="setup-co-head">Company {i + 2}</h2>
                  <Button variant="ghost" size="sm" icon="delete" onClick={() => { setMore(more.filter((_, j) => j !== i)); setMoreErrors(moreErrors.filter((_, j) => j !== i)); }}>
                    Remove
                  </Button>
                </div>
                <Field label="Company name" required error={moreErrors[i]?.name}>
                  {(p) => <TextInput {...p} value={m.name} onChange={(e) => setCo(i, { name: e.target.value })} maxLength={200} />}
                </Field>
                <div className="form-row">
                  <Field label="GSTIN" error={moreErrors[i]?.gstin} hint="Leave empty for a company without GST, such as Cash.">
                    {(p) => (
                      <TextInput
                        {...p}
                        className="input mono"
                        value={m.gstin}
                        maxLength={15}
                        onChange={(e) => {
                          const g = e.target.value.toUpperCase();
                          const st = stateFromGstin(g);
                          setCo(i, { gstin: g, state: st ?? m.state, pan: st && !m.pan ? g.slice(2, 12) : m.pan });
                        }}
                      />
                    )}
                  </Field>
                  <Field label="PAN" error={moreErrors[i]?.pan}>
                    {(p) => <TextInput {...p} className="input mono" value={m.pan} maxLength={10} onChange={(e) => setCo(i, { pan: e.target.value.toUpperCase() })} />}
                  </Field>
                </div>
                <div className="form-row">
                  <Field label="State">
                    {(p) => (
                      <Select {...p} value={m.state} onChange={(e) => setCo(i, { state: e.target.value })}>
                        <option value="">Choose a state</option>
                        {STATES.map(([c, n]) => (
                          <option key={c} value={c}>{c} · {n}</option>
                        ))}
                      </Select>
                    )}
                  </Field>
                  <Field label="Type of business">
                    {(p) => (
                      <Select {...p} value={m.type} onChange={(e) => setCo(i, { type: e.target.value })}>
                        <option value="trader">Trader</option>
                        <option value="distributor">Distributor or dealer</option>
                        <option value="manufacturer">Manufacturer</option>
                        <option value="service">Service business</option>
                        <option value="other">Other</option>
                      </Select>
                    )}
                  </Field>
                </div>
              </fieldset>
            ))}
            <div>
              <Button icon="add" onClick={() => setMore([...more, { name: "", gstin: "", pan: "", state: biz.state, type: biz.type }])}>
                Add another company
              </Button>
              <p className="field-hint">Run more than one company, with a different GSTIN and PAN, or a Cash book? Add each one here.</p>
            </div>
            {more.length ? (
              <fieldset className="field">
                <legend className="field-label">How to show your companies</legend>
                <label className="check"><input type="radio" name="setup-view" checked={view === "together"} onChange={() => setView("together")} /> All companies together: parties, to receive and to pay, and the Dashboard in one window</label>
                <label className="check"><input type="radio" name="setup-view" checked={view === "separate"} onChange={() => setView("separate")} /> Each company separately</label>
                <p className="field-hint">You can change this later in Profile &amp; Business.</p>
              </fieldset>
            ) : null}
            <div className="panel-actions">
              <Button variant="ghost" icon="back" onClick={onBack}>Back</Button>
              <Button type="submit" variant="primary">Next</Button>
            </div>
          </form>
        ) : null}

        {step === 2 ? (
          <form className="form" onSubmit={createBusiness} noValidate>
            <div className="panel-head">
              <h1>You, the Owner</h1>
              <p>Step 2 of 3. The Owner can do everything, including approving devices and restoring backups.</p>
            </div>
            {error ? <Banner tone="danger" title="Setup did not finish">{error}</Banner> : null}
            <div className="form-row">
              <Field label="Your name" required error={errors.ownerName}>
                {(p) => <TextInput {...p} value={owner.name} onChange={(e) => setOwner({ ...owner, name: e.target.value })} autoFocus autoComplete="name" />}
              </Field>
              <Field label="User ID" required error={errors.loginId} hint="What you type to sign in. Not case-sensitive.">
                {(p) => <TextInput {...p} value={owner.loginId} onChange={(e) => setOwner({ ...owner, loginId: e.target.value })} autoComplete="username" spellCheck={false} />}
              </Field>
            </div>
            <div className="form-row">
              <Field label="Password" required error={errors.password} hint="At least 10 characters. A short sentence works well.">
                {(p) => <PasswordInput {...p} value={owner.password} onChange={(e) => setOwner({ ...owner, password: e.target.value })} autoComplete="new-password" />}
              </Field>
              <Field label="Type the password again" required error={errors.confirm}>
                {(p) => <PasswordInput {...p} value={owner.confirm} onChange={(e) => setOwner({ ...owner, confirm: e.target.value })} autoComplete="new-password" />}
              </Field>
            </div>
            <div className="form-row">
              <Field label="Email" hint="Optional.">
                {(p) => <TextInput {...p} type="email" value={owner.email} onChange={(e) => setOwner({ ...owner, email: e.target.value })} autoComplete="email" />}
              </Field>
              <Field label="Mobile number" hint="Optional. Not used for sign-in.">
                {(p) => <TextInput {...p} type="tel" inputMode="tel" value={owner.mobile} onChange={(e) => setOwner({ ...owner, mobile: e.target.value })} autoComplete="tel" />}
              </Field>
            </div>
            <Banner tone="info" title="Next: your app code">
              After setup you will add Vahikosha to an authenticator app on your phone (Google Authenticator, Microsoft Authenticator or similar). The Owner and Administrators sign in with a 6-digit code from it.
            </Banner>
            <div className="panel-actions">
              <Button variant="ghost" icon="back" onClick={() => setStep(1)} disabled={busy}>Back</Button>
              <Button type="submit" variant="primary" busy={busy}>Create business</Button>
            </div>
          </form>
        ) : null}

        {step === 3 && recovery ? (
          <div className="form">
            <div className="panel-head">
              <h1>Write down your recovery code</h1>
              <p>Step 3 of 3. This is the only way to open your backups on a new server if this one is ever lost. Vahikosha cannot show it again or reset it.</p>
            </div>
            <p className="recovery" aria-label={`Recovery code ${recovery.split("").join(" ")}`}>{recovery}</p>
            <div className="toolbar">
              <CopyButton text={recovery} label="Copy code" />
              <Button size="sm" variant="ghost" icon="print" onClick={() => window.print()}>Print</Button>
            </div>
            <Banner tone="warning" title="Keep it on paper, somewhere safe">
              Do not keep it only on this device. Anyone with this code and a backup file can open your data.
            </Banner>
            <label className="check">
              <input type="checkbox" checked={kept} onChange={(e) => setKept(e.target.checked)} />
              <span>I have written down my recovery code and kept it safe.</span>
            </label>
            <div className="panel-actions">
              <span />
              <Button variant="primary" disabled={!kept} onClick={() => onDone(owner.loginId.trim().toLowerCase())}>
                Continue to sign in
              </Button>
            </div>
          </div>
        ) : null}
      </div>
    </Welcome>
  );
}

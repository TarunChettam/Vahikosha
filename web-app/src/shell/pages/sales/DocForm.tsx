// The order, quotation, enquiry and return form (new, and editing a draft). One document can
// cover several companies: each line picks its company, lines are grouped by company, and the
// party is the same party in each company (found through the All companies party links, or
// picked by hand). A salesperson may change a price; it stays on this document only. The
// previous billed price is shown for information and never applied. Short stock never blocks.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Field, Icon, Loading, PageHeader, Select, TextInput } from "../../../ui/kit";
import { dmy, percent, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { PartyPicker } from "../money/Entries";
import { inr, todayIso, toPaise } from "../money/shared";
import { FROM_LABEL, PreviousPricePanel, PriceText, gstLabel } from "../products/prices";
import { FreshnessBadge } from "../Tally";
import {
  Draft, DraftLine, DraftParty, KIND, LineQuote, docToDraft, draftProblems, draftToInput, draftTotals, emptyDraft, groupByCompany,
  isDateError, lineKey, lineMoney, parseQty, priceChanged, shortBy,
} from "./logic";
import { CompanyProductPicker, FreeStock, SellCo, useCompanies } from "./shared";
import type { Doc, Kind, Quote } from "./types";

type QuoteState = { q: Quote | null; loading: boolean; error: string | null };

function toLineQuote(q: Quote | null | undefined): LineQuote | null {
  if (!q) return null;
  return { list_rate_paise: q.list_rate_paise ?? null, gst_mode: q.gst_mode ?? "before", gst_rate_bp: q.product.gst_rate_bp, discount_bp: q.discount_bp ?? 0, sees_prices: q.sees_prices };
}

export function DocForm({ kind, editId, partyId, onCancel, onSaved }: { kind: Kind; editId?: string; partyId?: string; onCancel: () => void; onSaved: (id: string) => void }) {
  const s = useSession();
  const anchor = s.workspaceId;
  const { cos, error: cosError } = useCompanies();
  const [draft, setDraft] = useState<Draft | null>(editId ? null : () => emptyDraft(kind, todayIso()));
  const [label, setLabel] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [quotes, setQuotes] = useState<Record<string, QuoteState>>({});
  const [active, setActive] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [busy, setBusy] = useState<"draft" | "submit" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dateError, setDateError] = useState<string | null>(null);
  const dateRef = useRef<HTMLInputElement>(null);
  const [showProblems, setShowProblems] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [noLink, setNoLink] = useState<Record<string, boolean>>({});
  const tried = useRef(new Set<string>());

  // Editing: load the draft.
  useEffect(() => {
    if (!editId) return;
    bridge.api<Doc>("GET", s.ws(`/sales/docs/${editId}`)).then(
      (d) => (setDraft(docToDraft(d)), setLabel(d.label), d.parts.length && setAdding(d.parts[0]!.company.id)),
      (e) => setLoadError((e as Error).message),
    );
  }, [editId]); // eslint-disable-line react-hooks/exhaustive-deps

  // Opened from a party page: that party, in this company.
  useEffect(() => {
    if (!partyId || editId) return;
    bridge.api<{ id: string; name: string }>("GET", s.ws(`/parties/${partyId}`)).then(
      (p) => setDraft((d) => (d ? { ...d, parties: { ...d.parties, [anchor]: { id: p.id, name: p.name } } } : d)),
      () => undefined,
    );
  }, [partyId]); // eslint-disable-line react-hooks/exhaustive-deps

  const sellable = useMemo(() => (cos ?? []).filter((c) => c.create), [cos]);
  const coName = useCallback((id: string) => cos?.find((c) => c.id === id)?.name ?? s.sameOrg.find((w) => w.id === id)?.name ?? "this company", [cos, s.sameOrg]);
  const co = (id: string): SellCo | undefined => cos?.find((c) => c.id === id);

  const update = (f: (d: Draft) => Draft) => (setDraft((d) => (d ? f(d) : d)), setDirty(true));
  const setLine = (key: string, patch: Partial<DraftLine>) => update((d) => ({ ...d, lines: d.lines.map((l) => (l.key === key ? { ...l, ...patch } : l)) }));
  const setParty = (cid: string, p: DraftParty | null) => {
    tried.current.clear();
    setNoLink({});
    update((d) => ({ ...d, parties: { ...d.parties, [cid]: p } }));
  };

  // A company with lines and no party yet: find the same party there through the party links.
  const parts = draft ? groupByCompany(draft, anchor) : [];
  const known = parts.find((p) => p.party)?.party ?? null;
  const missing = parts.filter((p) => !p.party && p.lines.length).map((p) => p.company_id).join(",");
  useEffect(() => {
    if (!known || !missing) return;
    const want = missing.split(",").filter((c) => !tried.current.has(`${known.id}|${c}`));
    if (!want.length) return;
    want.forEach((c) => tried.current.add(`${known.id}|${c}`));
    bridge
      .api<{ members: { company: { id: string }; party: { id: string; name: string } }[] }>("GET", s.ws(`/companies/parties/${known.id}`))
      .then(
        (r) => {
          const found: Record<string, DraftParty> = {};
          const none: Record<string, boolean> = {};
          for (const c of want) {
            const m = r.members.find((x) => x.company.id === c);
            if (m) found[c] = { id: m.party.id, name: m.party.name };
            else none[c] = true;
          }
          setDraft((d) => (d ? { ...d, parties: { ...found, ...Object.fromEntries(Object.entries(d.parties).filter(([, v]) => v)) } } : d));
          setNoLink((n) => ({ ...n, ...none }));
        },
        () => setNoLink((n) => ({ ...n, ...Object.fromEntries(want.map((c) => [c, true])) })),
      );
  }, [known?.id, missing]); // eslint-disable-line react-hooks/exhaustive-deps

  const lineQuotes = useMemo(() => Object.fromEntries(Object.entries(quotes).map(([k, v]) => [k, toLineQuote(v.q)])), [quotes]);
  const setQuote = useCallback((key: string, v: QuoteState) => setQuotes((q) => ({ ...q, [key]: v })), []);

  async function save(submit: boolean) {
    if (!draft) return;
    const problems = draftProblems(draft, anchor, coName, toPaise);
    if (problems.length) {
      setShowProblems(true);
      setError(null);
      return;
    }
    setBusy(submit ? "submit" : "draft");
    setError(null);
    setDateError(null);
    try {
      const body = draftToInput(draft, anchor, lineQuotes, toPaise, submit);
      const out = editId ? await bridge.api<Doc>("PATCH", s.ws(`/sales/docs/${editId}`), body) : await bridge.api<Doc>("POST", s.ws("/sales/docs"), body);
      setDirty(false);
      onSaved(out.id);
    } catch (e) {
      const err = e as Error & { code?: string };
      const offline = err.code === "network" || (typeof navigator !== "undefined" && navigator.onLine === false);
      if (!offline && isDateError(err.code, err.message)) {
        setDateError(err.message);
        dateRef.current?.focus();
      } else setError(offline ? "Vahikosha is not reachable. Nothing was lost: the form stays as it is; save again when you are back online." : err.message);
    } finally {
      setBusy(null);
    }
  }

  const back = () => {
    if (dirty && !window.confirm("Leave without saving? What you typed here will be lost.")) return;
    onCancel();
  };

  if (loadError) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onCancel}>Back</Button></div>
        <Banner tone="danger" title="Could not open this draft">{loadError}</Banner>
      </div>
    );
  }
  if (!draft || !cos) {
    return cosError ? <div className="page"><Banner tone="danger">{cosError}</Banner></div> : <Loading label="Opening the form" />;
  }
  if (!sellable.length) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onCancel}>Back</Button></div>
        <Banner tone="warning" title="Your role cannot make sales documents">Ask your Owner to give your role Sales: create.</Banner>
      </div>
    );
  }

  const k = draft.kind;
  const many = sellable.length > 1;
  const totals = draftTotals(draft.lines, lineQuotes, toPaise);
  const anyPrices = draft.lines.some((l) => quotes[l.key]?.q?.sees_prices);
  const problems = showProblems ? draftProblems(draft, anchor, coName, toPaise) : [];
  const defaultCo = draft.lines.at(-1)?.company_id ?? (co(anchor)?.create ? anchor : sellable[0]!.id);
  const addTo = adding ?? defaultCo;
  const activeQuote = active ? quotes[active] : undefined;
  const activeLine = draft.lines.find((l) => l.key === active) ?? null;
  const submitLabel = k === "order" ? "Submit order" : k === "quotation" ? "Save and mark sent" : k === "return" ? "Submit return" : null;

  return (
    <div
      className="page sales-form-page"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key === "Enter") (e.preventDefault(), void save(false));
      }}
    >
      <div><Button icon="back" variant="ghost" onClick={back}>{editId ? "Back to the document" : "Sales & Orders"}</Button></div>
      <PageHeader title={editId ? `Edit ${KIND[k].one.toLowerCase()} ${label ?? ""}` : `New ${KIND[k].one.toLowerCase()}`}
        subtitle={k === "order" ? "Orders stay in Vahikosha. The invoice is made in Tally and linked here afterwards." : k === "return" ? "A request to take goods back. The credit note is made in Tally and linked here." : undefined} />
      {problems.length ? (
        <Banner tone="danger" title="Before saving">
          <ul className="reason-list">{problems.map((p) => <li key={p}>{p}</li>)}</ul>
        </Banner>
      ) : null}
      {error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
      {dateError ? <Banner tone="danger" title="Not saved">Check the date: {dateError}</Banner> : null}

      <Card>
        <div className="form-grid-3">
          <Field label={many ? `Party in ${coName(parts[0]?.company_id ?? anchor)}` : "Party"} required>
            {() => (
              <PartyPicker ws={parts[0]?.company_id ?? anchor} value={parts[0]?.party ?? null} autoFocus={!editId && !partyId}
                onChange={(p) => setParty(parts[0]?.company_id ?? anchor, p ? { id: p.id, name: p.name } : null)} />
            )}
          </Field>
          <Field label="Date" error={dateError} hint="More than 7 days back needs an Owner or Accountant.">{(p) => <TextInput {...p} ref={dateRef} type="date" value={draft.doc_date} onChange={(e) => (setDateError(null), update((d) => ({ ...d, doc_date: e.target.value })))} />}</Field>
          {k === "quotation" ? <Field label="Valid until">{(p) => <TextInput {...p} type="date" value={draft.valid_until} min={draft.doc_date} onChange={(e) => update((d) => ({ ...d, valid_until: e.target.value }))} />}</Field> : null}
          {k === "enquiry" || k === "quotation" ? <Field label="Follow up on">{(p) => <TextInput {...p} type="date" value={draft.follow_up_on} onChange={(e) => update((d) => ({ ...d, follow_up_on: e.target.value }))} />}</Field> : null}
        </div>
        {k === "return" ? (
          <div style={{ marginTop: 16 }}>
            <Field label="Why the goods are returned" hint="For example: damaged in transport, wrong shade sent.">
              {(p) => <textarea {...p} className="input textarea" maxLength={500} value={draft.return_reason} onChange={(e) => update((d) => ({ ...d, return_reason: e.target.value }))} />}
            </Field>
          </div>
        ) : null}
      </Card>

      <div className="sales-form">
        <div className="form">
          {parts.map((p, i) => (
            <section key={p.company_id} className="card part-edit" aria-label={`${coName(p.company_id)} lines`}>
              <header className="part-edit-head">
                <h2 className="card-title">{many || parts.length > 1 ? coName(p.company_id) : "Products"}</h2>
                {i > 0 ? (
                  <div className="part-party">
                    {p.party ? (
                      <span className="cell-sub">Party here: <span className="cell-main">{p.party.name}</span> <Button size="sm" variant="ghost" onClick={() => setParty(p.company_id, null)}>Change</Button></span>
                    ) : (
                      <Field label={`Party in ${coName(p.company_id)}`} required hint={noLink[p.company_id] ? `No party in ${coName(p.company_id)} is linked to ${known?.name ?? "this party"} yet. Pick it here.` : known ? "Looking for the same party there…" : undefined}>
                        {() => <PartyPicker ws={p.company_id} value={null} onChange={(x) => x && setParty(p.company_id, { id: x.id, name: x.name })} />}
                      </Field>
                    )}
                  </div>
                ) : null}
              </header>
              {k === "return" && p.party ? (
                <ReturnInvoice ws={p.company_id} partyId={p.party.id} value={draft.invoices[p.company_id] ?? ""} onChange={(v) => update((d) => ({ ...d, invoices: { ...d.invoices, [p.company_id]: v } }))} />
              ) : null}
              {p.lines.length === 0 ? <p className="muted">No products for {coName(p.company_id)} yet.</p> : (
                <ol className="line-list">
                  {p.lines.map((l) => (
                    <LineCard key={l.key} line={l} n={draft.lines.indexOf(l) + 1} kind={k} anchorPath={s.ws("")} party={p.party} cos={sellable} quote={quotes[l.key]}
                      active={active === l.key} onActive={() => setActive(l.key)} onChange={(patch) => setLine(l.key, patch)} setQuote={setQuote}
                      onRemove={() => (update((d) => ({ ...d, lines: d.lines.filter((x) => x.key !== l.key) })), active === l.key && setActive(null))} />
                  ))}
                </ol>
              )}
            </section>
          ))}

          <Card title="Add a product">
            <div className="add-line">
              {many ? (
                <Field label="Company">
                  {(fp) => (
                    <Select {...fp} value={addTo} onChange={(e) => setAdding(e.target.value)}>
                      {sellable.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
                    </Select>
                  )}
                </Field>
              ) : null}
              <Field label="Product">
                {() => (
                  <CompanyProductPicker ws={addTo} onPick={(pr) => {
                    const key = lineKey();
                    update((d) => ({ ...d, lines: [...d.lines, { key, company_id: addTo, product: { id: pr.id, name: pr.name, unit: pr.unit }, qty: "1", rate: "", reason: "", note: "" }] }));
                    setActive(key);
                    setTimeout(() => document.getElementById(`qty-${key}`)?.focus(), 0);
                  }} />
                )}
              </Field>
            </div>
          </Card>

          <Card>
            <Field label="Notes" hint="Seen by your team on this document.">
              {(p) => <textarea {...p} className="input textarea" maxLength={2000} value={draft.notes} onChange={(e) => update((d) => ({ ...d, notes: e.target.value }))} />}
            </Field>
          </Card>
        </div>

        <aside className="sales-side" aria-label="Line details">
          {activeLine && activeQuote ? <QuoteDetails line={activeLine} st={activeQuote} kind={k} /> : (
            <Card title="Line details"><p className="muted">Choose a party and a product line to see its price, scheme, free stock and previous billed price.</p></Card>
          )}
        </aside>
      </div>

      <div className="save-bar sales-total-bar">
        <div className="total-bar-sums" aria-live="polite">
          {anyPrices ? (
            <>
              <span className="num">Before GST {inr(totals.before_gst)}</span>
              <span className="num">GST {inr(totals.gst)}</span>
              <span className="num cell-main">With GST {inr(totals.with_gst)}</span>
              <span className="cell-sub">Estimate{totals.missing ? `, ${totals.missing} line${totals.missing === 1 ? "" : "s"} not priced yet` : ""}. Worked out again when saved.</span>
            </>
          ) : <span className="cell-sub">{draft.lines.length} line{draft.lines.length === 1 ? "" : "s"}</span>}
        </div>
        <div className="filters">
          <Button variant="ghost" className="bar-cancel" onClick={back}>Cancel</Button>
          <Button busy={busy === "draft"} disabled={!!busy} onClick={() => void save(false)} title="Ctrl+Enter">{k === "enquiry" ? "Save enquiry" : "Save draft"}</Button>
          {submitLabel ? <Button variant="primary" icon="forward" busy={busy === "submit"} disabled={!!busy} onClick={() => void save(true)}>{submitLabel}</Button> : null}
        </div>
      </div>
    </div>
  );
}

// ---------- one line ----------

function LineCard({ line: l, n, kind, anchorPath, party, cos, quote, active, onActive, onChange, onRemove, setQuote }: {
  line: DraftLine; n: number; kind: Kind; anchorPath: string; party: DraftParty | null; cos: SellCo[]; quote: QuoteState | undefined;
  active: boolean; onActive: () => void; onChange: (p: Partial<DraftLine>) => void; onRemove: () => void; setQuote: (k: string, v: QuoteState) => void;
}) {
  const n3 = parseQty(l.qty);
  // The server's quote for this party, product and quantity (debounced while typing).
  const [want, setWant] = useState<string | null>(null);
  useEffect(() => {
    const key = party && l.product && n3 ? `${l.company_id}|${party.id}|${l.product.id}|${n3}` : null;
    const t = setTimeout(() => setWant(key), 250);
    return () => clearTimeout(t);
  }, [party?.id, l.product?.id, l.company_id, n3]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!want) return;
    const [cid, pid, prod, q] = want.split("|");
    let live = true;
    setQuote(l.key, { q: quote?.q ?? null, loading: true, error: null });
    bridge.api<Quote>("GET", `${anchorPath}/sales/quote?workspace_id=${cid}&party_id=${pid}&product_id=${prod}&qty=${q}`).then(
      (r) => live && setQuote(l.key, { q: r, loading: false, error: null }),
      (e) => live && setQuote(l.key, { q: null, loading: false, error: (e as Error).message }),
    );
    return () => {
      live = false;
    };
  }, [want]); // eslint-disable-line react-hooks/exhaustive-deps

  const q = quote?.q;
  const lq = toLineQuote(q);
  const changed = !!q?.sees_prices && priceChanged(l, lq, toPaise);
  const noPrice = q && q.sees_prices && q.list_rate_paise == null && kind !== "enquiry";
  const typed = l.rate.trim() ? toPaise(l.rate) : null;
  const short = q ? shortBy(n3 != null ? n3 + (q.free_qty ?? 0) : null, q.free_stock.free_qty) : 0;
  const many = cos.length > 1;
  return (
    <li className={`line-card${active ? " line-active" : ""}`} onFocus={onActive} onClick={onActive}>
      <div className="line-main">
        <div className="line-product">
          <span className="line-no num" aria-hidden>{n}</span>
          <div>
            <div className="cell-main">{l.product?.name}</div>
            <div className="cell-sub">
              {q?.scheme ? <span>{q.scheme.text}{q.free_qty ? ` (+${qty(q.free_qty, q.product.unit)} free)` : ""}</span> : null}
              {quote?.loading ? <span> Checking price…</span> : null}
            </div>
          </div>
        </div>
        {many ? (
          <label className="line-field line-co">
            <span className="line-label">Company</span>
            <Select value={l.company_id} aria-label={`Company for line ${n}`} onChange={(e) => onChange({ company_id: e.target.value })}>
              {cos.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
            </Select>
          </label>
        ) : null}
        <label className="line-field">
          <span className="line-label">Quantity{l.product?.unit ? ` (${l.product.unit})` : ""}</span>
          <input id={`qty-${l.key}`} className="input input-num" inputMode="decimal" value={l.qty} aria-invalid={n3 == null || undefined}
            aria-label={`Quantity for line ${n}`} onChange={(e) => onChange({ qty: e.target.value })} />
        </label>
        {q?.sees_prices ? (
          <label className="line-field">
            <span className="line-label">Rate {gstLabel(q.gst_mode ?? "before")}</span>
            <input className="input input-num" inputMode="decimal" value={l.rate} aria-label={`Rate for line ${n}`}
              placeholder={q.list_rate_paise != null ? (q.list_rate_paise / 100).toFixed(2) : "Enter rate"} onChange={(e) => onChange({ rate: e.target.value })} />
          </label>
        ) : null}
        <div className="line-field line-amount">
          <span className="line-label">Amount</span>
          <span className="num cell-main">{q?.sees_prices && n3 != null && (typed ?? q.list_rate_paise) != null ? inr(estimate(typed ?? q.list_rate_paise!, q, n3, changed)) : "—"}</span>
        </div>
        <Button size="sm" variant="ghost" icon="delete" aria-label={`Remove line ${n}`} onClick={(e) => (e.stopPropagation(), onRemove())} />
      </div>
      <div className="line-info">
        {!party ? <span className="cell-sub">Choose the party to see the price.</span> : null}
        {quote?.error ? <span className="field-error"><Icon name="status-danger" size={16} />{quote.error}</span> : null}
        {q ? (
          <>
            {q.sees_prices && q.price ? <span className="cell-sub">List {q.list_rate_paise != null ? inr(q.list_rate_paise) : "—"} · {FROM_LABEL[q.price.from]}{q.price.list ? ` (${q.price.list.name})` : ""}{q.discount_bp ? (changed ? ` · scheme ${percent(q.discount_bp)} off not applied: rate typed by hand` : ` · ${percent(q.discount_bp)} off`) : ""}</span> : null}
            {noPrice ? <Badge tone="warning">No price for this party yet: enter a rate</Badge> : null}
            {!q.sees_prices && kind !== "enquiry" ? <span className="cell-sub">Priced by the office's price list.</span> : null}
            {kind !== "return" ? <FreeStock f={q.free_stock} unit={q.product.unit} /> : null}
            {short && kind === "order" ? <Badge tone="warning">Short by {qty(short, q.product.unit)}: will stay pending</Badge> : null}
          </>
        ) : null}
      </div>
      {changed ? (
        <div className="line-changed">
          <Badge tone="info">Changed price, this {kind === "quotation" ? "quotation" : "order"} only</Badge>
          <label className="line-field line-reason">
            <span className="line-label">Reason (optional)</span>
            <input className="input" value={l.reason} maxLength={300} aria-label={`Reason for the changed price on line ${n}`} onChange={(e) => onChange({ reason: e.target.value })} />
          </label>
          <Button size="sm" variant="ghost" onClick={() => onChange({ rate: "", reason: "" })}>Use list price</Button>
        </div>
      ) : null}
      {active && quote ? <div className="line-details-inline"><QuoteDetails line={l} st={quote} kind={kind} /></div> : null}
    </li>
  );
}

function estimate(rate: number, q: Quote, n3: number, typedByHand: boolean) {
  // Same sums as the server; a rate typed by hand gets no scheme discount on top (logic.lineDiscount).
  return lineMoney(rate, q.gst_mode ?? "before", q.product.gst_rate_bp, n3, typedByHand ? 0 : q.discount_bp ?? 0).before;
}

// ---------- the details of the line in focus ----------

function QuoteDetails({ line, st, kind }: { line: DraftLine; st: QuoteState; kind: Kind }) {
  if (st.loading && !st.q) return <Card title="Line details"><Loading label="Checking price" /></Card>;
  if (st.error) return <Card title="Line details"><Banner tone="danger">{st.error}</Banner></Card>;
  const q = st.q;
  if (!q) return <Card title="Line details"><p className="muted">Choose the party to see the price.</p></Card>;
  return (
    <div className="stack">
      <Card title={q.product.name} actions={<span className="cell-sub">{q.company.name}</span>}>
        <div className="stack-sm">
          {q.sees_prices ? (
            <>
              <div className="kv-row"><span className="muted">List price</span>{q.price ? <PriceText e={{ ...q.price, id: "", starts_on: q.price.starts_on ?? "", reason: null, source: "manual", set_at: 0, set_by: null }} /> : <span className="muted">No price for this party</span>}</div>
              {q.price ? <div className="kv-row"><span className="muted">Price from</span><span>{FROM_LABEL[q.price.from]}{q.price.list ? `: ${q.price.list.name}` : ""}</span></div> : null}
              {q.product.mrp_paise ? <div className="kv-row"><span className="muted">MRP</span><span className="num">{inr(q.product.mrp_paise)}</span></div> : null}
              <div className="kv-row"><span className="muted">GST</span><span className="num">{percent(q.product.gst_rate_bp)}</span></div>
            </>
          ) : <p className="cell-sub">Prices are not shown for your role. The office's price list applies.</p>}
          <div className="kv-row"><span className="muted">Free stock</span><FreeStock f={q.free_stock} unit={q.product.unit} want={kind === "order" ? (parseQty(line.qty) ?? 0) + q.free_qty : null} /></div>
          {q.free_stock.tally_qty != null ? <p className="cell-sub">Tally {qty(q.free_stock.tally_qty, q.product.unit)} less {qty(q.free_stock.on_orders_qty, q.product.unit)} on confirmed orders. Short stock never stops an order; the rest stays pending.</p> : null}
          <div className="kv-row"><span className="muted">Tally copy</span><FreshnessBadge f={q.free_stock.freshness} /></div>
        </div>
      </Card>
      <Card title="Schemes for this party">
        {q.schemes?.length ? (
          <ul className="plain-list scheme-list">
            {q.schemes.map((sc) => (
              <li key={sc.id}>
                <span>{sc.text}{sc.free_for_qty ? ` (+${qty(sc.free_for_qty, q.product.unit)} free)` : ""}</span>
                {sc.best ? <Badge tone="success">Applied</Badge> : null}
                {sc.effective_before_gst_paise != null ? <span className="cell-sub num">works out {inr(sc.effective_before_gst_paise)}</span> : null}
              </li>
            ))}
          </ul>
        ) : q.scheme ? <p>{q.scheme.text}</p> : <p className="muted">No scheme applies at this quantity.</p>}
      </Card>
      {q.previous ? (
        <div>
          <PreviousPricePanel p={q.previous} />
          <p className="cell-sub info-note"><Icon name="status-info" size={16} /> For information only. It is never put on the order by itself.</p>
        </div>
      ) : null}
    </div>
  );
}

// ---------- returns: which Tally invoice ----------

type PartyInvoice = { guid: string; number: string | null; date: string; voucher_type: string; amount_paise: number | null; items: { item: string; qty: number; unit: string | null }[] };

function ReturnInvoice({ ws, partyId, value, onChange }: { ws: string; partyId: string; value: string; onChange: (v: string) => void }) {
  const [rows, setRows] = useState<PartyInvoice[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setRows(null);
    setErr(null);
    bridge.api<{ invoices: PartyInvoice[] }>("GET", `/w/${ws}/sales/invoices-for-party?workspace_id=${ws}&party_id=${encodeURIComponent(partyId)}`).then(
      (r) => live && setRows(r.invoices),
      (e) => live && (setErr((e as Error).message), setRows([])),
    );
    return () => {
      live = false;
    };
  }, [ws, partyId]);
  return (
    <Field label="Tally invoice the goods came on (optional)" hint={err ?? (rows && !rows.length ? "No sales invoice for this party in the Tally copy." : "Sales invoices to this party in the Tally copy, newest first.")}>
      {(p) => (
        <Select {...p} value={value} disabled={!rows} onChange={(e) => onChange(e.target.value)}>
          <option value="">{rows ? "Not chosen" : "Loading…"}</option>
          {(rows ?? []).map((v) => (
            <option key={v.guid} value={v.guid}>
              {[v.number ?? v.voucher_type, dmy(v.date), v.amount_paise != null ? inr(v.amount_paise) : null, v.items[0] ? `${v.items[0].item}${v.items.length > 1 ? ` +${v.items.length - 1}` : ""}` : null].filter(Boolean).join(" · ")}
            </option>
          ))}
        </Select>
      )}
    </Field>
  );
}

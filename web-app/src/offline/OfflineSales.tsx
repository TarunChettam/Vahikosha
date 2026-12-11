// Orders and return requests with no signal. Prices, schemes, free quantities and free stock come
// from the phone's copy (GST-correct, worked out like the server); the copy's age is always shown.
// Saving puts the whole document in the encrypted outbox in one step. It is sent with
// offline:true when the phone is back online, and the server gives the number then.

import { useMemo, useState } from "react";
import { Badge, Banner, Button, Card, EmptyState, Field, Icon, Select, TextInput } from "../ui/kit";
import { SearchBox, useDebounced } from "../ui/list";
import { dmy, percent, qty } from "../ui/money";
import { inr, toPaise, todayIso } from "../shell/pages/money/shared";
import { Draft, DraftParty, emptyDraft, groupByCompany, lineKey, lineMoney, parseQty } from "../shell/pages/sales/logic";
import { cleared, OutboxItem } from "./outbox";
import {
  aboveMrp, draftQuotes, findCompany, invoiceProducts, lineDiscount, lineRate, offlineProblems, offlineTotals, OfflineQuote, outboxItemFor, packAge,
  PackCompany, PackParty, PackProduct, SalesPack,
} from "./salesPack";
import { addToOutbox, replaceSalesDoc } from "./store";

const when = (ms: number) => new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(ms);

/** "Prices and stock as of …", with a warning when the copy is old. */
export function PackAge({ pack }: { pack: SalesPack }) {
  const age = packAge(pack.made_at, Date.now());
  return age.stale ? (
    <Banner tone="warning" title={`Prices and stock as of ${when(pack.made_at)} (${age.text})`}>
      This copy is old. Prices, schemes and stock may have changed; Vahikosha checks them again when the document is sent, and an order whose prices changed waits for approval.
    </Banner>
  ) : (
    <p className="cell-sub"><Icon name="stale-data" size={16} /> Prices and stock as of {when(pack.made_at)} ({age.text}). Checked again when sent.</p>
  );
}

/** Pick a party, then write an order or a return request; or fix one Vahikosha refused. */
export function OfflineSales({ pack, editing, onDone }: { pack: SalesPack; editing: OutboxItem | null; onDone: () => void }) {
  const home = findCompany(pack, pack.workspace_id) ?? pack.companies[0];
  const [q, setQ] = useState("");
  const dq = useDebounced(q, 150);
  const [start, setStart] = useState<{ kind: "order" | "return"; co: PackCompany; party: PackParty } | null>(null);
  const shown = useMemo(() => {
    const t = dq.trim().toLowerCase();
    return (home?.parties ?? []).filter((p) => !t || p.name.toLowerCase().includes(t) || (p.phone ?? "").includes(t)).slice(0, 60);
  }, [home, dq]);

  if (editing?.draft) {
    const conflict = editing.error_code === "conflict";
    const d = editing.draft as Draft;
    return (
      <OfflineDocForm pack={pack} initial={conflict ? { ...d, id: crypto.randomUUID() } : d} createdAt={editing.created_at}
        note={conflict ? "Vahikosha already has a document with this phone's ID. Check Sales & Orders first: saving here sends it as a new document." : `Vahikosha did not accept it: ${editing.error ?? ""}`}
        replaces={editing.id} onDone={onDone} />
    );
  }
  if (start) {
    const d = emptyDraft(start.kind, todayIso());
    d.parties = { [start.co.id]: { id: start.party.id, name: start.party.name } };
    return <OfflineDocForm pack={pack} initial={d} onDone={() => (setStart(null), onDone())} onCancel={() => setStart(null)} />;
  }
  if (!home) {
    return <EmptyState icon="offline" title="No company to sell in"><p>Your role cannot write orders in these companies.</p></EmptyState>;
  }
  return (
    <div className="stack">
      <PackAge pack={pack} />
      <SearchBox value={q} onChange={setQ} placeholder="Find your party" />
      {home.parties.length === 0 ? <p className="muted">No parties are assigned to you in {home.name}.</p> : null}
      <ul className="fu-list">
        {shown.map((p) => (
          <li key={p.id} className="fu-row">
            <div className="fu-main">
              <span className="cell-main">{p.name}</span>
              <span className="cell-sub">{p.invoices.length ? `${p.invoices.length} recent invoice${p.invoices.length === 1 ? "" : "s"}` : "No invoice in the last 90 days"}{p.linked.length ? ` · also in ${p.linked.map((l) => findCompany(pack, l.company_id)?.name).filter(Boolean).join(", ")}` : ""}</span>
            </div>
            <div className="fu-actions">
              <Button size="sm" variant="primary" icon="sales-order" onClick={() => setStart({ kind: "order", co: home, party: p })}>Order</Button>
              <Button size="sm" icon="back" onClick={() => setStart({ kind: "return", co: home, party: p })}>Return</Button>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}

function OfflineDocForm({ pack, initial, createdAt, note, replaces, onDone, onCancel }: {
  pack: SalesPack; initial: Draft; createdAt?: number; note?: string; replaces?: string; onDone: () => void; onCancel?: () => void;
}) {
  const [d, setD] = useState<Draft>(initial);
  const [problems, setProblems] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [addCo, setAddCo] = useState(groupByCompany(initial, pack.workspace_id)[0]?.company_id ?? pack.workspace_id);
  const quotes = useMemo(() => draftQuotes(pack, d), [pack, d]);
  const parts = groupByCompany(d, pack.workspace_id);
  const firstParty = parts.find((p) => p.party)?.party ?? null;
  const firstPack = firstParty ? findCompany(pack, parts.find((p) => p.party)!.company_id)?.parties.find((p) => p.id === firstParty.id) : undefined;
  const totals = offlineTotals(d, quotes, toPaise);
  const anyPrices = d.lines.some((l) => quotes[l.key]?.sees_prices);
  const isReturn = d.kind === "return";
  const sellCos = pack.companies;

  const set = (f: (x: Draft) => Draft) => setD((x) => f(x));
  const addProduct = (co: PackCompany, p: PackProduct, qtyText = "1") =>
    set((x) => {
      const parties = { ...x.parties };
      if (!parties[co.id]) {
        // The same party in that company, when the two are linked.
        const link = firstPack?.linked.find((l) => l.company_id === co.id);
        if (link) parties[co.id] = { id: link.party_id, name: link.name };
      }
      return { ...x, parties, lines: [...x.lines, { key: lineKey(), company_id: co.id, product: { id: p.id, name: p.name, unit: p.unit }, qty: qtyText, rate: "", reason: "", note: "" }] };
    });

  async function save() {
    const found = offlineProblems(pack, d, toPaise);
    setProblems(found);
    if (found.length) return;
    setBusy(true);
    setError(null);
    try {
      const item = cleared(outboxItemFor(pack, d, toPaise, Date.now(), createdAt));
      // Fixed under a new ID: the old item goes and its photos follow the new one, in one step.
      if (replaces && replaces !== item.id) await replaceSalesDoc(replaces, item);
      else await addToOutbox(item);
      onDone();
    } catch (e) {
      setError(`Not saved on this phone: ${(e as Error).message}. What you typed is still here.`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      className="stack"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key === "Enter") (e.preventDefault(), void save());
      }}
    >
      <Card title={`${replaces ? "Fix" : "New"} ${isReturn ? "return request" : "order"} · ${firstParty?.name ?? ""}`}
        actions={onCancel ? <Button size="sm" variant="ghost" onClick={() => (d.lines.length && !window.confirm("Leave without saving? What you typed here will be lost.") ? undefined : onCancel())}>Other party</Button> : <Button size="sm" variant="ghost" onClick={onDone}>Back</Button>}>
        <div className="form">
          {note ? <Banner tone="danger">{note}</Banner> : null}
          <PackAge pack={pack} />
          {problems.length ? <Banner tone="danger" title="Before saving"><ul className="reason-list">{problems.map((p) => <li key={p}>{p}</li>)}</ul></Banner> : null}
          {error ? <Banner tone="danger">{error}</Banner> : null}
          <div className="form-row">
            <Field label="Date" hint="The day it was written. An order that reaches Vahikosha more than 7 days later waits for approval.">{(p) => <TextInput {...p} type="date" value={d.doc_date} onChange={(e) => set((x) => ({ ...x, doc_date: e.target.value }))} />}</Field>
          </div>
          {isReturn ? (
            <Field label="Why the goods are returned" hint="For example: damaged in transport, wrong shade sent.">
              {(p) => <textarea {...p} className="input textarea" rows={2} maxLength={500} value={d.return_reason} onChange={(e) => set((x) => ({ ...x, return_reason: e.target.value }))} />}
            </Field>
          ) : null}
        </div>
      </Card>

      {parts.map((part, i) => {
        const co = findCompany(pack, part.company_id);
        if (!co) return null;
        const pp = part.party ? co.parties.find((p) => p.id === part.party!.id) : undefined;
        return (
          <section key={part.company_id} className="card part-edit" aria-label={`${co.name} lines`}>
            <header className="part-edit-head">
              <h2 className="card-title">{sellCos.length > 1 || parts.length > 1 ? co.name : "Products"}</h2>
              {i > 0 || !part.party || replaces ? (
                <PartyChoice co={co} value={part.party} hint={firstParty && !part.party ? `No party in ${co.name} is linked to ${firstParty.name} on this phone. Pick it here.` : undefined}
                  onChange={(p) => set((x) => ({ ...x, parties: { ...x.parties, [co.id]: p } }))} />
              ) : null}
            </header>
            {isReturn && pp ? <ReturnInvoice co={co} party={pp} value={d.invoices[co.id] ?? ""} onChange={(v) => set((x) => ({ ...x, invoices: { ...x.invoices, [co.id]: v } }))}
              onAdd={(p, n) => addProduct(co, p, n)} /> : null}
            {part.lines.length === 0 ? <p className="muted">No products for {co.name} yet.</p> : (
              <ol className="line-list">
                {part.lines.map((l) => {
                  const pr = l.product ? co.products.find((p) => p.id === l.product!.id) : undefined;
                  return (
                    <OfflineLine key={l.key} n={d.lines.indexOf(l) + 1} co={co} product={pr} kind={d.kind} qtyText={l.qty} rate={l.rate} reason={l.reason} name={l.product?.name ?? ""}
                      quote={quotes[l.key] ?? null} packMadeAt={pack.made_at}
                      onChange={(patch) => set((x) => ({ ...x, lines: x.lines.map((y) => (y.key === l.key ? { ...y, ...patch } : y)) }))}
                      onRemove={() => set((x) => ({ ...x, lines: x.lines.filter((y) => y.key !== l.key) }))} />
                  );
                })}
              </ol>
            )}
          </section>
        );
      })}

      <Card title="Add a product">
        <div className="add-line">
          {sellCos.length > 1 ? (
            <Field label="Company">
              {(fp) => <Select {...fp} value={addCo} onChange={(e) => setAddCo(e.target.value)}>{sellCos.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Select>}
            </Field>
          ) : null}
          <ProductSearch co={findCompany(pack, addCo) ?? sellCos[0]!} onPick={(co, p) => addProduct(co, p)} />
        </div>
      </Card>

      <Card>
        <Field label="Notes" hint="Seen by your team on this document.">
          {(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} value={d.notes} onChange={(e) => set((x) => ({ ...x, notes: e.target.value }))} />}
        </Field>
      </Card>

      <div className="save-bar sales-total-bar">
        <div className="total-bar-sums" aria-live="polite">
          {anyPrices ? (
            <>
              <span className="num">Before GST {inr(totals.before_gst)}</span>
              <span className="num">GST {inr(totals.gst)}</span>
              <span className="num cell-main">With GST {inr(totals.with_gst)}</span>
              <span className="cell-sub">Estimate from the phone's copy{totals.missing ? `, ${totals.missing} line${totals.missing === 1 ? "" : "s"} not priced` : ""}. Number given when sent.</span>
            </>
          ) : <span className="cell-sub">{d.lines.length} line{d.lines.length === 1 ? "" : "s"} · number given when sent</span>}
        </div>
        <div className="filters">
          <Button variant="primary" icon="approve" busy={busy} onClick={() => void save()} title="Ctrl+Enter">Save on this phone</Button>
        </div>
      </div>
    </div>
  );
}

function PartyChoice({ co, value, hint, onChange }: { co: PackCompany; value: DraftParty | null; hint?: string; onChange: (p: DraftParty | null) => void }) {
  if (value) return <span className="cell-sub">Party here: <span className="cell-main">{value.name}</span> <Button size="sm" variant="ghost" onClick={() => onChange(null)}>Change</Button></span>;
  return (
    <Field label={`Party in ${co.name}`} required hint={hint}>
      {(p) => (
        <Select {...p} value="" onChange={(e) => {
          const x = co.parties.find((y) => y.id === e.target.value);
          if (x) onChange({ id: x.id, name: x.name });
        }}>
          <option value="">Choose</option>
          {co.parties.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
        </Select>
      )}
    </Field>
  );
}

function ProductSearch({ co, onPick }: { co: PackCompany; onPick: (co: PackCompany, p: PackProduct) => void }) {
  const [q, setQ] = useState("");
  const dq = useDebounced(q, 120);
  const hits = useMemo(() => {
    const t = dq.trim().toLowerCase();
    if (!t) return [];
    return co.products.filter((p) => [p.name, p.brand, p.barcode, p.tally_item, ...p.other_names].some((x) => x?.toLowerCase().includes(t))).slice(0, 8);
  }, [co, dq]);
  if (!co.sees_products) return <p className="muted">Your role cannot see the products of {co.name}.</p>;
  return (
    <div className="stack-sm">
      <SearchBox value={q} onChange={setQ} placeholder={`Find a product in ${co.name}`} />
      <ul className="plain-list">
        {hits.map((p) => (
          <li key={p.id}>
            <button type="button" className="menu-item" onClick={() => (onPick(co, p), setQ(""))}>
              <span className="cell-main">{p.name}</span>
              <span className="cell-sub">{[p.brand, p.pack_size, p.free_stock.free_qty != null ? `${qty(p.free_stock.free_qty, p.unit)} free` : "Not in Tally"].filter(Boolean).join(" · ")}</span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function OfflineLine({ n, co, product, kind, qtyText, rate, reason, name, quote: q, packMadeAt, onChange, onRemove }: {
  n: number; co: PackCompany; product: PackProduct | undefined; kind: Draft["kind"]; qtyText: string; rate: string; reason: string; name: string;
  quote: OfflineQuote | null; packMadeAt: number; onChange: (p: { qty?: string; rate?: string; reason?: string }) => void; onRemove: () => void;
}) {
  const n3 = parseQty(qtyText);
  const r = lineRate({ rate }, q, toPaise);
  const typed = !!rate.trim() && r != null && r !== q?.list_rate_paise;
  const disc = lineDiscount({ rate }, q, toPaise);
  const unit = product?.unit ?? null;
  const fs = product?.free_stock;
  const short = kind === "order" && fs?.free_qty != null && n3 != null && n3 + (q?.free_qty ?? 0) > Math.max(0, fs.free_qty);
  return (
    <li className="line-card">
      <div className="line-main">
        <div className="line-product">
          <span className="line-no num" aria-hidden>{n}</span>
          <div>
            <div className="cell-main">{name}</div>
            {!product ? <div className="field-error">Not in the phone's copy any more.</div> : null}
            {q?.scheme ? <div className="cell-sub">{q.scheme.text}{q.free_qty ? ` (+${qty(q.free_qty, unit)} free)` : ""}</div> : null}
          </div>
        </div>
        <label className="line-field">
          <span className="line-label">Quantity{unit ? ` (${unit})` : ""}</span>
          <input className="input input-num" inputMode="decimal" value={qtyText} aria-invalid={n3 == null || undefined} aria-label={`Quantity for line ${n}`} onChange={(e) => onChange({ qty: e.target.value })} />
        </label>
        {q?.sees_prices ? (
          <label className="line-field">
            <span className="line-label">Rate {q.gst_mode === "with" ? "with GST" : "before GST"}</span>
            <input className="input input-num" inputMode="decimal" value={rate} aria-label={`Rate for line ${n}`}
              placeholder={q.list_rate_paise != null ? (q.list_rate_paise / 100).toFixed(2) : "Enter rate"} onChange={(e) => onChange({ rate: e.target.value })} />
          </label>
        ) : null}
        <div className="line-field line-amount">
          <span className="line-label">Amount</span>
          <span className="num cell-main">{q?.sees_prices && n3 != null && r != null ? inr(lineMoney(r, q.gst_mode, q.gst_rate_bp, n3, disc).before) : "—"}</span>
        </div>
        <Button size="sm" variant="ghost" icon="delete" aria-label={`Remove line ${n}`} onClick={onRemove} />
      </div>
      <div className="line-info">
        {q?.sees_prices ? (
          <span className="cell-sub">
            {q.list_rate_paise != null ? `List ${inr(q.list_rate_paise)}${q.price_from ? ` · ${q.price_from}` : ""}` : null}
            {disc ? ` · ${percent(disc)} off` : ""}
            {typed && q.discount_bp ? ` · ${q.scheme?.text ?? "Scheme"} not applied: rate typed by hand` : ""}
          </span>
        ) : q ? <span className="cell-sub">Priced by the office's price list when sent.</span> : null}
        {q?.sees_prices && q.list_rate_paise == null && !rate.trim() ? <Badge tone="warning">No price on this phone: enter a rate, or the office prices it when sent</Badge> : null}
        {q?.sees_prices && r != null && aboveMrp(r, q.gst_mode, q.gst_rate_bp, q.mrp_paise) ? <Badge tone="warning">Above the MRP: it will wait for approval</Badge> : null}
        {kind === "order" && fs ? (
          <span className="cell-sub num">
            {fs.free_qty == null ? "Not in Tally" : `${qty(fs.free_qty, unit)} free`} · stock as of {when(packMadeAt)}{co.freshness.state === "stale" || co.freshness.state === "never" ? " (Tally copy was already out of date)" : ""}
          </span>
        ) : null}
        {short ? <Badge tone="warning">May be short: will stay pending</Badge> : null}
      </div>
      {typed ? (
        <div className="line-changed">
          <Badge tone="info">Changed price, this {kind === "return" ? "return" : "order"} only</Badge>
          <label className="line-field line-reason">
            <span className="line-label">Reason (optional)</span>
            <input className="input" value={reason} maxLength={300} aria-label={`Reason for the changed price on line ${n}`} onChange={(e) => onChange({ reason: e.target.value })} />
          </label>
          <Button size="sm" variant="ghost" onClick={() => onChange({ rate: "", reason: "" })}>Use list price</Button>
        </div>
      ) : null}
    </li>
  );
}

function ReturnInvoice({ co, party, value, onChange, onAdd }: { co: PackCompany; party: PackParty; value: string; onChange: (v: string) => void; onAdd: (p: PackProduct, qty: string) => void }) {
  const inv = party.invoices.find((v) => v.guid === value) ?? null;
  return (
    <div className="stack-sm">
      <Field label="Tally invoice the goods came on (optional)" hint={party.invoices.length ? "Sales invoices of the last 90 days in the phone's copy, newest first." : "No sales invoice for this party in the last 90 days on this phone."}>
        {(p) => (
          <Select {...p} value={value} onChange={(e) => onChange(e.target.value)}>
            <option value="">Not chosen</option>
            {party.invoices.map((v) => (
              <option key={v.guid} value={v.guid}>
                {[v.number ?? v.voucher_type, dmy(v.date), v.amount_paise != null ? inr(v.amount_paise) : null, v.items[0] ? `${v.items[0].item}${v.items.length > 1 ? ` +${v.items.length - 1}` : ""}` : null].filter(Boolean).join(" · ")}
              </option>
            ))}
          </Select>
        )}
      </Field>
      {inv ? (
        <ul className="plain-list">
          {invoiceProducts(co, inv).map(({ item, product }, i) => (
            <li key={`${item.item}-${i}`} className="fu-row">
              <div className="fu-main">
                <span className="cell-main">{item.item}</span>
                <span className="cell-sub num">{qty(item.qty, item.unit)} sold</span>
              </div>
              {product ? <Button size="sm" icon="add" onClick={() => onAdd(product, (item.qty / 1000).toString())}>Return this</Button> : <span className="cell-sub">Not a product here</span>}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

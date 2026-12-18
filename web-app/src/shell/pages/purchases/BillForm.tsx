// The bill's header and totals: company, supplier (as printed and its Tally ledger), buyer GSTIN,
// bill number and date, IRN, goods or expense, godown, and the amounts at the foot of the bill.
// Fields the QR code gave carry "Read from QR" (not signature-checked); fields the reader was
// unsure of are marked. Business rules stay in logic.ts; this only lays them out.

import { useEffect, useId, useState, type ReactNode } from "react";
import { Badge, Icon, Select } from "../../../ui/kit";
import { rupees } from "../../../ui/money";
import { useSession } from "../../session";
import { closeEnough, expectedTotal, fromQr, KIND_LABEL, lineSum, MONEY_KEYS, MONEY_LABEL, moneyText, parseMoney, type Header, type MoneyKey } from "./logic";
import { TallyPicker } from "./TallyPicker";
import type { Bill, BillKind, Line } from "./types";

/** A labelled field with its badges ("Read from QR", "Unsure") and a hint, wired for screen readers. */
function PField({ label, qr, unsure, hint, wide, children }: {
  label: string; qr?: boolean; unsure?: boolean; hint?: ReactNode; wide?: boolean;
  children: (p: { id: string; "aria-describedby"?: string }) => ReactNode;
}) {
  const id = useId();
  const noteId = `${id}-note`;
  const note = unsure ? "The reader was unsure of this. Check it against the bill." : hint;
  return (
    <div className={`field pb-field${unsure ? " pb-unsure" : ""}${wide ? " pb-wide" : ""}`}>
      <label htmlFor={id} className="field-label pb-label">
        <span>{label}</span>
        {qr ? <Badge tone="info"><Icon name="qr-code" size={16} /> Read from QR</Badge> : null}
        {unsure ? <Badge tone="warning">Unsure</Badge> : null}
      </label>
      {children({ id, "aria-describedby": note ? noteId : undefined })}
      {note ? <p id={noteId} className="field-hint">{note}</p> : null}
    </div>
  );
}

/** Rupees in a box: the person's own text while typing, paise on leaving it. */
function MoneyInput({ id, value, onChange, readOnly, describedBy, label }: { id: string; value: number | null; onChange: (v: number | null) => void; readOnly: boolean; describedBy?: string; label?: string }) {
  const shown = moneyText(value);
  const [text, setText] = useState(shown);
  const [bad, setBad] = useState(false);
  useEffect(() => (setText(shown), setBad(false)), [shown]);
  const commit = () => {
    if (text === shown) return;
    const v = parseMoney(text);
    if (v === undefined) return setBad(true);
    setBad(false);
    onChange(v);
  };
  return (
    <>
      <input id={id} className="input num" inputMode="decimal" value={text} readOnly={readOnly} aria-describedby={describedBy} aria-label={label}
        aria-invalid={bad || undefined} onChange={(e) => setText(e.target.value)} onBlur={commit} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), commit())} />
      {bad ? <span className="field-error" role="alert">Enter an amount in rupees, like 1,250.50.</span> : null}
    </>
  );
}

/** Text in a box: kept as typed (so Save sees it at once), tidied when the box is left. */
function TextBox({ p, value, onChange, readOnly, upper, ...rest }: { p: { id: string; "aria-describedby"?: string }; value: string | null; onChange: (v: string | null) => void; readOnly: boolean; upper?: boolean; maxLength?: number; type?: string; className?: string }) {
  const tidy = (t: string) => (upper ? t.trim().toUpperCase().replace(/\s+/g, "") : t.trim()) || null;
  return <input {...p} className={`input ${rest.className ?? ""}`} type={rest.type} maxLength={rest.maxLength} value={value ?? ""} readOnly={readOnly}
    onChange={(e) => onChange(e.target.value === "" ? null : e.target.value)}
    onBlur={(e) => {
      const t = tidy(e.target.value);
      if (t !== value) onChange(t);
    }} />;
}

export function BillHeader({ bill, h, set, editable, onCompany }: {
  bill: Bill; h: Header; set: (patch: Partial<Header>) => void; editable: boolean;
  /** The company changed: saved at once, so the ledger and godowns of that company are found. */
  onCompany: (ws: string | null) => void;
}) {
  const s = useSession();
  const unsure = (k: string) => bill.unsure_fields.includes(k);
  const ro = !editable;
  const cos = s.sameOrg.length ? s.sameOrg : [s.workspace];
  const knownCo = !h.workspace_id || cos.some((c) => c.id === h.workspace_id);
  return (
    <div className="pb-header">
      <PField label="Company" unsure={unsure("buyer_gstin") && !h.workspace_id} hint={!h.workspace_id ? "Found from the buyer GSTIN. Choose it if it was not found." : undefined}>
        {(p) => (
          <Select {...p} value={h.workspace_id ?? ""} disabled={ro} onChange={(e) => onCompany(e.target.value || null)}>
            <option value="">Not found yet</option>
            {cos.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
            {!knownCo ? <option value={h.workspace_id!}>{bill.company?.name ?? "Another company"}</option> : null}
          </Select>
        )}
      </PField>
      <PField label="Goods or expense">
        {(p) => (
          <Select {...p} value={h.kind} disabled={ro} onChange={(e) => set({ kind: e.target.value as BillKind })}>
            {(Object.keys(KIND_LABEL) as BillKind[]).map((k) => <option key={k} value={k}>{KIND_LABEL[k]}</option>)}
          </Select>
        )}
      </PField>
      <PField label="Supplier name (as printed)" unsure={unsure("supplier_name")}>
        {(p) => <TextBox p={p} value={h.supplier_name} readOnly={ro} maxLength={200} onChange={(v) => set({ supplier_name: v })} />}
      </PField>
      <PField label="Supplier GSTIN" qr={fromQr(bill, "supplier_gstin", h.supplier_gstin)} unsure={unsure("supplier_gstin")}>
        {(p) => <TextBox p={p} value={h.supplier_gstin} readOnly={ro} upper maxLength={20} className="mono" onChange={(v) => set({ supplier_gstin: v })} />}
      </PField>
      <PField label="Supplier ledger in Tally" wide hint={h.supplier_ledger && h.supplier_ledger === bill.supplier_ledger && bill.supplier_gstin ? "Found by the supplier's GSTIN, or chosen before." : "Choose the supplier's ledger from the company's Tally copy."}>
        {(p) => (
          <TallyPicker ws={h.workspace_id} kind="ledgers" value={h.supplier_ledger} disabled={ro} invalid={!h.supplier_ledger && !!h.workspace_id}
            label="Supplier ledger in Tally" describedBy={p["aria-describedby"]} onChange={(v) => set({ supplier_ledger: v })} />
        )}
      </PField>
      <PField label="Bill number" qr={fromQr(bill, "bill_no", h.bill_no)} unsure={unsure("bill_no")}>
        {(p) => <TextBox p={p} value={h.bill_no} readOnly={ro} maxLength={60} className="mono" onChange={(v) => set({ bill_no: v })} />}
      </PField>
      <PField label="Bill date" qr={fromQr(bill, "bill_date", h.bill_date)} unsure={unsure("bill_date")}>
        {(p) => <TextBox p={p} type="date" value={h.bill_date} readOnly={ro} onChange={(v) => set({ bill_date: v })} />}
      </PField>
      <PField label="Buyer GSTIN (your company)" qr={fromQr(bill, "buyer_gstin", h.buyer_gstin)} unsure={unsure("buyer_gstin")}>
        {(p) => <TextBox p={p} value={h.buyer_gstin} readOnly={ro} upper maxLength={20} className="mono" onChange={(v) => set({ buyer_gstin: v })} />}
      </PField>
      <PField label="IRN (e-invoice)" qr={fromQr(bill, "irn", h.irn)} unsure={unsure("irn")}>
        {(p) => <TextBox p={p} value={h.irn} readOnly={ro} maxLength={100} className="mono" onChange={(v) => set({ irn: v })} />}
      </PField>
      {h.kind === "goods" ? (
        <PField label="Godown" hint={bill.godowns.length ? "Where the goods go. The Owner sets the usual one in Settings." : "Tally has no godowns for this company."}>
          {(p) => bill.godowns.length ? (
            <Select {...p} value={h.godown ?? ""} disabled={ro || !h.workspace_id} onChange={(e) => set({ godown: e.target.value || null })}>
              <option value="">Not chosen</option>
              {bill.godowns.map((g) => <option key={g} value={g}>{g}</option>)}
              {h.godown && !bill.godowns.includes(h.godown) ? <option value={h.godown}>{h.godown}</option> : null}
            </Select>
          ) : <TextBox p={p} value={h.godown} readOnly={ro || !h.workspace_id} maxLength={200} onChange={(v) => set({ godown: v })} />}
        </PField>
      ) : null}
      <PField label="Notes" wide>
        {(p) => <TextBox p={p} value={h.notes} readOnly={ro} maxLength={1000} onChange={(v) => set({ notes: v })} />}
      </PField>
    </div>
  );
}

/** The amounts at the foot of the bill, with what they should add up to beside them. */
export function Totals({ bill, h, lines, set, editable }: { bill: Bill; h: Header; lines: Line[]; set: (patch: Partial<Header>) => void; editable: boolean }) {
  const id = useId();
  const linesTaxable = lineSum(lines, "taxable");
  const expected = expectedTotal(h);
  const unsure = (k: MoneyKey) => bill.unsure_fields.includes(k);
  return (
    <div className="pb-totals">
      <dl className="pb-totals-grid">
        {MONEY_KEYS.map((k) => (
          <div key={k} className={`pb-total-row${k === "total" ? " pb-grand" : ""}${unsure(k) ? " pb-unsure" : ""}`}>
            <dt><label htmlFor={`${id}-${k}`}>{MONEY_LABEL[k]}</label>{unsure(k) ? <> <Badge tone="warning">Unsure</Badge></> : null}</dt>
            <dd><MoneyInput id={`${id}-${k}`} value={h[k]} readOnly={!editable} onChange={(v) => set({ [k]: v } as Partial<Header>)} /></dd>
          </div>
        ))}
      </dl>
      <ul className="plain-list pb-sums" aria-label="What the amounts add up to">
        <SumRow label="Lines add up to" value={linesTaxable} against={h.taxable} what="the taxable value" />
        <SumRow label="Taxable + taxes + charges" value={expected} against={h.total} what="the bill total" />
      </ul>
    </div>
  );
}

function SumRow({ label, value, against, what }: { label: string; value: number | null; against: number | null; what: string }) {
  if (value == null) return null;
  const ok = closeEnough(value, against);
  return (
    <li className="pb-sum-row">
      <span className="cell-sub">{label}</span>
      <span className="num">{rupees(value)}</span>
      {against == null ? null : ok ? <Badge tone="success">Matches {what}</Badge> : <Badge tone="warning">{rupees(value - against)} off {what}</Badge>}
    </li>
  );
}

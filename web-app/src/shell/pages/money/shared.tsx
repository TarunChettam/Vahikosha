// Shared pieces for parties, receivables and the dashboard: shapes from the server, the ageing
// and trend charts, and the follow-up dialogs.

import { FormEvent, useId, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Dialog, Field, Select, TextInput } from "../../../ui/kit";
import { dmy, rupees } from "../../../ui/money";
import { useSession } from "../../session";

export type Bucket = { key: string; label: string; paise: number };
export type Ageing = { total_paise: number; overdue_paise: number; disputed_paise: number; buckets: Bucket[] };
export type PartyRef = { id: string; name: string; phone?: string | null };
export type Person = { id: string; name: string; role_code: string; role: string };
export type Lists = { groups: { id: string; name: string; parties: number }[]; territories: { id: string; name: string; parties: number }[]; people: Person[] };

export type BillRow = {
  ledger: string; bill: string; pending_paise: number; side: "receivable" | "payable"; bill_date: string | null; due_date: string | null;
  days_old: number | null; overdue_days: number; bucket: string; disputed: boolean; party: PartyRef | null;
  received_not_in_tally_paise?: number;
};

export type FollowUp = {
  id: string; party: PartyRef; kind: "call" | "visit" | "note" | "promise" | "dispute" | "balance_confirmation";
  note: string | null; next_date: string | null; assigned_to: { id: string; name: string } | null;
  promise_paise: number | null; promise_date: string | null; paid_paise?: number; bill: string | null;
  bc_as_of: string | null; bc_balance_paise: number | null; status: string; state: string;
  closed_note: string | null; created_at: number; created_by: { id: string; name: string }; offline: boolean; phone: string | null;
};

export const KIND_LABEL: Record<FollowUp["kind"], string> = {
  call: "Call", visit: "Visit", note: "Note", promise: "Promise to pay", dispute: "Dispute", balance_confirmation: "Balance confirmation",
};

/** "₹12,34,567.00" */
export const inr = (p: number) => `₹${rupees(p)}`;

/** Rupees typed by a person ("1,500.50") -> paise, or null if not a valid amount. */
export function toPaise(s: string): number | null {
  const t = s.replace(/[,\s₹]/g, "");
  if (!/^\d{1,11}(\.\d{1,2})?$/.test(t)) return null;
  const [w, f = ""] = t.split(".");
  return Number(w) * 100 + Number((f + "00").slice(0, 2));
}

export function todayIso() {
  // India's date, which is what the server uses for due dates.
  const ist = new Date(Date.now() + 330 * 60000);
  return ist.toISOString().slice(0, 10);
}

export function PartyLink({ party, fallback }: { party: PartyRef | null; fallback?: string }) {
  const s = useSession();
  if (!party) return <span className="cell-main">{fallback ?? "—"}</span>;
  return (
    <button type="button" className="link-btn cell-main" onClick={() => s.openParty(party.id)}>
      {party.name}
    </button>
  );
}

export function StateBadge({ f }: { f: FollowUp }) {
  const map: Record<string, [string, "neutral" | "success" | "warning" | "danger" | "info"]> = {
    open: ["Open", "info"], due_today: ["Due today", "warning"], broken: ["Broken", "danger"], kept: ["Kept", "success"],
    done: ["Done", "success"], cancelled: ["Cancelled", "neutral"], resolved: ["Resolved", "success"], sent: ["Sent", "info"],
    confirmed: ["Confirmed", "success"], disputed: ["Disputed", "danger"],
  };
  const [label, tone] = map[f.state] ?? [f.state, "neutral"];
  return <Badge tone={tone}>{label}</Badge>;
}

/** Ageing as horizontal bars, one per bucket, single colour (magnitude). Values are labelled,
 *  so the chart reads without colour, and the same numbers are listed beside it. */
export function AgeingBars({ a, onPick, active }: { a: Ageing; onPick?: (key: string) => void; active?: string }) {
  const max = Math.max(1, ...a.buckets.map((b) => b.paise));
  const rows = a.buckets.filter((b) => b.key !== "no_date" || b.paise > 0);
  return (
    <div className="hbars" role="list" aria-label="Pending by age of bill">
      {rows.map((b) => (
        <button
          key={b.key}
          type="button"
          role="listitem"
          className="hbar"
          aria-pressed={active === b.key || undefined}
          disabled={!onPick}
          onClick={() => onPick?.(active === b.key ? "" : b.key)}
          title={`${b.label}: ${inr(b.paise)}`}
        >
          <span className="hbar-label">{b.label}</span>
          <span className="hbar-track"><span className="hbar-fill" style={{ width: `${(b.paise / max) * 100}%` }} /></span>
          <span className="hbar-value num">{inr(b.paise)}</span>
        </button>
      ))}
    </div>
  );
}

/** Daily amounts as columns with a hover readout. One series: no legend; the card title names it. */
export function TrendColumns({ points, label }: { points: { date: string; paise: number }[]; label: string }) {
  const [hover, setHover] = useState<number | null>(null);
  const max = Math.max(1, ...points.map((p) => p.paise));
  const total = points.reduce((s, p) => s + p.paise, 0);
  const shown = hover != null ? points[hover] : null;
  return (
    <div className="trend">
      <p className="trend-readout" aria-live="polite">
        {shown ? <><span className="num">{inr(shown.paise)}</span> <span className="muted">on {dmy(shown.date)}</span></> : <><span className="num">{inr(total)}</span> <span className="muted">in {points.length} days</span></>}
      </p>
      <div className="trend-plot" role="img" aria-label={`${label}: ${inr(total)} over ${points.length} days`} onMouseLeave={() => setHover(null)}>
        {points.map((p, i) => (
          <span key={p.date} className="trend-col" data-active={hover === i || undefined} onMouseEnter={() => setHover(i)} onFocus={() => setHover(i)} tabIndex={-1}>
            <span className="trend-fill" style={{ height: p.paise ? `${Math.max(3, (p.paise / max) * 100)}%` : 0 }} />
          </span>
        ))}
      </div>
      <div className="trend-axis muted"><span>{dmy(points[0]?.date)}</span><span>Today</span></div>
    </div>
  );
}

type FollowKind = FollowUp["kind"];

/** Record a call, visit, note, promise, dispute or balance confirmation for a party. */
export function FollowUpDialog({ open, party, kind: initial, bills, onClose, onSaved }: {
  open: boolean; party: PartyRef; kind?: FollowKind; bills?: string[]; onClose: () => void; onSaved: () => void;
}) {
  const s = useSession();
  const formId = useId();
  const [kind, setKind] = useState<FollowKind>(initial ?? "call");
  const [note, setNote] = useState("");
  const [next, setNext] = useState("");
  const [amount, setAmount] = useState("");
  const [pdate, setPdate] = useState("");
  const [bill, setBill] = useState("");
  const [asOf, setAsOf] = useState(todayIso());
  const [bal, setBal] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    const body: Record<string, unknown> = { party_id: party.id, kind, note: note || null };
    if (kind === "call" || kind === "visit" || kind === "note") body.next_date = next || null;
    if (kind === "promise") {
      const p = toPaise(amount);
      if (!p || !pdate) return setError("Enter the amount and the date they promised.");
      body.promise_paise = p;
      body.promise_date = pdate;
    }
    if (kind === "dispute") {
      if (!note.trim()) return setError("Say what the dispute is about.");
      body.bill = bill || null;
    }
    if (kind === "balance_confirmation") {
      const p = toPaise(bal);
      if (p == null) return setError("Enter the balance as on the date.");
      body.bc_as_of = asOf;
      body.bc_balance_paise = -p;
    }
    setBusy(true);
    try {
      await bridge.api("POST", s.ws("/follow-ups"), body);
      setNote(""); setNext(""); setAmount(""); setPdate(""); setBill(""); setBal("");
      onSaved();
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open={open}
      title={`Follow-up: ${party.name}`}
      onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>Save</Button></>}
    >
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="What happened">
          {(p) => (
            <Select {...p} value={kind} onChange={(e) => setKind(e.target.value as FollowKind)}>
              {(Object.keys(KIND_LABEL) as FollowKind[]).map((k) => <option key={k} value={k}>{KIND_LABEL[k]}</option>)}
            </Select>
          )}
        </Field>
        {kind === "promise" ? (
          <div className="form-row">
            <Field label="Amount promised (₹)" required>{(p) => <TextInput {...p} inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} />}</Field>
            <Field label="By date" required>{(p) => <TextInput {...p} type="date" min={todayIso()} value={pdate} onChange={(e) => setPdate(e.target.value)} />}</Field>
          </div>
        ) : null}
        {kind === "dispute" && bills?.length ? (
          <Field label="Bill" hint="Leave empty if the dispute is about the whole account.">
            {(p) => (
              <Select {...p} value={bill} onChange={(e) => setBill(e.target.value)}>
                <option value="">Whole account</option>
                {bills.map((b) => <option key={b} value={b}>{b || "On account"}</option>)}
              </Select>
            )}
          </Field>
        ) : null}
        {kind === "balance_confirmation" ? (
          <div className="form-row">
            <Field label="Balance as on">{(p) => <TextInput {...p} type="date" value={asOf} onChange={(e) => setAsOf(e.target.value)} />}</Field>
            <Field label="Balance they owe (₹)" hint="As shown in your books on that date.">{(p) => <TextInput {...p} inputMode="decimal" value={bal} onChange={(e) => setBal(e.target.value)} />}</Field>
          </div>
        ) : null}
        <Field label={kind === "dispute" ? "What is disputed" : "Note"} required={kind === "dispute"}>
          {(p) => <textarea {...p} className="input textarea" rows={3} maxLength={2000} value={note} onChange={(e) => setNote(e.target.value)} />}
        </Field>
        {kind === "call" || kind === "visit" || kind === "note" ? (
          <Field label="Next follow-up on" hint="It appears in the follow-ups for that day.">
            {(p) => <TextInput {...p} type="date" min={todayIso()} value={next} onChange={(e) => setNext(e.target.value)} />}
          </Field>
        ) : null}
      </form>
    </Dialog>
  );
}

const CLOSE_AS: Record<string, { id: string; label: string }[]> = {
  promise: [{ id: "kept", label: "Kept (paid)" }, { id: "cancelled", label: "Cancelled" }],
  dispute: [{ id: "resolved", label: "Resolved" }],
  balance_confirmation: [{ id: "confirmed", label: "Confirmed by the party" }, { id: "disputed", label: "Party disagrees" }],
};

/** Close a follow-up; for calls and visits, optionally book the next one. */
export function CloseFollowUpDialog({ f, onClose, onSaved }: { f: FollowUp | null; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const formId = useId();
  const options = f ? CLOSE_AS[f.kind] ?? [{ id: "done", label: "Done" }, { id: "cancelled", label: "Cancelled" }] : [];
  const [status, setStatus] = useState("");
  const [note, setNote] = useState("");
  const [next, setNext] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const chosen = status || options[0]?.id || "";

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!f) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/follow-ups/${f.id}/close`), { status: chosen, note: note || null, next_date: next || null });
      setNote(""); setNext(""); setStatus("");
      onSaved();
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open={!!f}
      size="sm"
      title={f ? `${KIND_LABEL[f.kind]}: ${f.party.name}` : ""}
      onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>Save</Button></>}
    >
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Close as">
          {(p) => (
            <Select {...p} value={chosen} onChange={(e) => setStatus(e.target.value)}>
              {options.map((o) => <option key={o.id} value={o.id}>{o.label}</option>)}
            </Select>
          )}
        </Field>
        <Field label="Note">{(p) => <textarea {...p} className="input textarea" rows={2} maxLength={2000} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
        {f && ["call", "visit", "note"].includes(f.kind) ? (
          <Field label="Next follow-up on" hint="Optional.">{(p) => <TextInput {...p} type="date" min={todayIso()} value={next} onChange={(e) => setNext(e.target.value)} />}</Field>
        ) : null}
      </form>
    </Dialog>
  );
}

/** A follow-up as one line in a list. */
export function FollowUpRow({ f, onClose, showParty = true }: { f: FollowUp; onClose?: (f: FollowUp) => void; showParty?: boolean }) {
  const when = f.kind === "promise" ? f.promise_date : f.kind === "balance_confirmation" ? f.bc_as_of : f.next_date;
  const open = f.status === "open" || f.status === "sent";
  return (
    <li className="fu-row">
      <div className="fu-main">
        <div className="fu-head">
          <Badge>{KIND_LABEL[f.kind]}</Badge>
          <StateBadge f={f} />
          {showParty ? <PartyLink party={f.party} /> : null}
          {f.offline ? <Badge tone="info">Saved offline</Badge> : null}
        </div>
        {f.kind === "promise" ? (
          <p className="num">{inr(f.promise_paise ?? 0)} by {dmy(f.promise_date)}{f.paid_paise ? <span className="muted"> · paid since: {inr(f.paid_paise)}</span> : null}</p>
        ) : null}
        {f.kind === "dispute" && f.bill ? <p>Bill <span className="mono">{f.bill}</span></p> : null}
        {f.kind === "balance_confirmation" ? <p className="num">Balance {inr(Math.abs(f.bc_balance_paise ?? 0))} as on {dmy(f.bc_as_of)}</p> : null}
        {f.note ? <p>{f.note}</p> : null}
        {f.closed_note ? <p className="muted">Closed: {f.closed_note}</p> : null}
        <p className="cell-sub">
          {f.created_by.name} · {new Intl.DateTimeFormat("en-IN", { dateStyle: "medium" }).format(f.created_at)}
          {when && f.kind !== "promise" ? ` · next ${dmy(when)}` : ""}
          {f.assigned_to && f.assigned_to.id !== f.created_by.id ? ` · for ${f.assigned_to.name}` : ""}
        </p>
      </div>
      <div className="fu-actions">
        {f.phone ? <a className="btn btn-ghost btn-sm" href={`tel:${f.phone.replace(/[^\d+]/g, "")}`} aria-label={`Call ${f.party.name}`}>Call</a> : null}
        {open && onClose ? <Button size="sm" onClick={() => onClose(f)}>Close</Button> : null}
      </div>
    </li>
  );
}

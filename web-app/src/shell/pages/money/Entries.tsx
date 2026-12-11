// Receipts, payments made and daily expenses: writing them, checking them, and pressing
// "Push to Tally". Nothing reaches Tally until the Owner or an Accountant presses that button.

import { FormEvent, useEffect, useId, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Icon, Loading, Select, TextInput } from "../../../ui/kit";
import { Pager, SearchBox, Segmented, useDebounced } from "../../../ui/list";
import { dmy, rupees } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { BillRow, inr, PartyLink, PartyRef, toPaise, todayIso } from "./shared";
import { Attachments, FilesBadge } from "../attachments/Attachments";
import { checkChosen, DEFAULT_LIMITS, formatBytes, newClientId, prepareFile, PrepareError, type Prepared } from "../attachments/image";
import { explain } from "../attachments/logic";
import { uploadFile } from "../attachments/useAttachments";

export type Kind = "receipt" | "payment" | "expense";
export type Entry = {
  id: string; kind: Kind; number: number; label: string; entry_date: string; party: PartyRef | null; amount_paise: number;
  mode: "cash" | "cheque" | "upi" | "bank"; cash_bank_ledger: string | null; expense_ledger: string | null; reference: string | null;
  cheque_date: string | null; cheque_bank: string | null; narration: string | null;
  status: "draft" | "submitted" | "checked" | "pushed" | "cancelled"; offline: boolean; review_note: string | null;
  collected_by: { id: string; name: string } | null; handover_id: string | null; checked_by: { id: string; name: string } | null;
  cancel_reason: string | null; tally_voucher_number: string | null; pushed_at: number | null; in_tally_copy: boolean | null;
  created_at: number; created_by: { id: string; name: string }; version: number;
  allocations?: { bill: string; amount_paise: number }[];
  attachments?: { id: string; file_name: string; mime: string; size_bytes: number }[];
  /** Phase 5d: active files; null when this person's role does not show files. */
  attachments_count?: number | null;
  push: null | { id: string; status: "queued" | "sent" | "created" | "refused" | "cancelled"; error: string | null; explained: string | null; requested_at: number; requested_by: string | null; waits_for_ledger: boolean };
};
export type MoneySettings = {
  settings: { receipt_voucher_type: string; payment_voucher_type: string; expense_voucher_type: string; default_cash_ledger: string | null; require_check: boolean };
  cash_bank_ledgers: string[]; expense_ledgers: string[]; receipt_voucher_types: string[]; payment_voucher_types: string[];
};

export const KIND_NAME: Record<Kind, string> = { receipt: "Receipt", payment: "Payment made", expense: "Expense" };
const MODE_NAME = { cash: "Cash", cheque: "Cheque", upi: "UPI", bank: "Bank transfer" } as const;

/** Where an entry stands, in a word or two. */
export function EntryState({ e }: { e: Entry }) {
  if (e.status === "pushed") return e.in_tally_copy ? <Badge tone="success">In Tally</Badge> : <Badge tone="success">Pushed</Badge>;
  if (e.status === "cancelled") return <Badge>Cancelled</Badge>;
  if (e.push?.status === "queued" || e.push?.status === "sent") return <Badge tone="info">{e.push.waits_for_ledger ? "Waiting for new ledger" : "Going to Tally"}</Badge>;
  if (e.push?.status === "refused") return <Badge tone="danger">Tally refused</Badge>;
  if (e.status === "draft") return <Badge>Draft</Badge>;
  if (e.status === "checked") return <Badge tone="info">Checked</Badge>;
  return <Badge tone="warning">Waiting</Badge>;
}

// ---------- a party picker that searches ----------

export function PartyPicker({ value, onChange, autoFocus, ws }: { value: PartyRef | null; onChange: (p: PartyRef | null) => void; autoFocus?: boolean; ws?: string }) {
  const s = useSession();
  const path = (p: string) => (ws ? `/w/${ws}${p}` : s.ws(p));
  const id = useId();
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<PartyRef[]>([]);
  const [active, setActive] = useState(0);
  const dq = useDebounced(q.trim(), 200);
  useEffect(() => {
    if (dq.length < 1) return setHits([]);
    let live = true;
    bridge.api<{ parties: PartyRef[] }>("GET", path(`/search?q=${encodeURIComponent(dq)}`)).then((r) => live && (setHits(r.parties), setActive(0)), () => undefined);
    return () => {
      live = false;
    };
  }, [dq, s, ws]); // eslint-disable-line react-hooks/exhaustive-deps
  if (value) {
    return (
      <div className="picked">
        <span className="cell-main">{value.name}</span>
        <Button size="sm" variant="ghost" onClick={() => onChange(null)}>Change</Button>
      </div>
    );
  }
  return (
    <div className="search picker">
      <Icon name="search" size={16} />
      <input
        id={id}
        className="input"
        role="combobox"
        aria-label="Party"
        aria-expanded={hits.length > 0}
        aria-controls={`${id}-list`}
        aria-autocomplete="list"
        aria-activedescendant={hits[active] ? `${id}-opt-${active}` : undefined}
        autoFocus={autoFocus}
        autoComplete="off"
        placeholder="Type the party's name or phone"
        value={q}
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(hits.length - 1, a + 1)));
          else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
          else if (e.key === "Enter" && hits[active]) (e.preventDefault(), onChange(hits[active]));
        }}
      />
      {hits.length ? (
        <ul id={`${id}-list`} role="listbox" className="search-results">
          {hits.map((h, i) => (
            <li key={h.id} id={`${id}-opt-${i}`} role="option" aria-selected={i === active} className="search-hit" onMouseDown={(e) => (e.preventDefault(), onChange(h))}>
              <span className="cell-main">{h.name}</span>
              {h.phone ? <span className="cell-sub">{h.phone}</span> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

// ---------- settling bills ----------

type Alloc = { bill: string; amount: string };

/** Fill bills oldest first with the amount received. */
export function autoAllocate(bills: { bill: string; left: number }[], amount: number): Alloc[] {
  let rest = amount;
  const out: Alloc[] = [];
  for (const b of bills) {
    if (rest <= 0) break;
    if (b.left <= 0) continue;
    const take = Math.min(rest, b.left);
    out.push({ bill: b.bill, amount: (take / 100).toFixed(2) });
    rest -= take;
  }
  return out;
}

function BillsEditor({ bills, allocs, onChange, amount }: { bills: { bill: string; left: number; due: string | null; overdue: number }[]; allocs: Alloc[]; onChange: (a: Alloc[]) => void; amount: number | null }) {
  const get = (b: string) => allocs.find((a) => a.bill === b)?.amount ?? "";
  const set = (b: string, v: string) => {
    const rest = allocs.filter((a) => a.bill !== b);
    onChange(v ? [...rest, { bill: b, amount: v }] : rest);
  };
  const total = allocs.reduce((s, a) => s + (toPaise(a.amount) ?? 0), 0);
  return (
    <fieldset className="fieldset">
      <legend className="field-label">Bills it settles</legend>
      <div className="table-wrap">
        <table className="table table-compact">
          <thead><tr><th>Bill</th><th className="hide-sm">Due</th><th className="num-col">Pending</th><th className="num-col">This entry (₹)</th></tr></thead>
          <tbody>
            {bills.map((b) => (
              <tr key={b.bill}>
                <td className="mono">{b.bill || "On account"} {b.overdue ? <Badge tone="danger">{b.overdue} days overdue</Badge> : null}</td>
                <td className="num hide-sm">{dmy(b.due)}</td>
                <td className="num num-col">{rupees(b.left)}</td>
                <td className="num-col">
                  <input className="input input-num" inputMode="decimal" aria-label={`Amount for bill ${b.bill}`} value={get(b.bill)} onChange={(e) => set(b.bill, e.target.value)} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="toolbar">
        <span className="cell-sub">
          {amount != null && total < amount ? `${inr(amount - total)} goes on account (not against a bill).` : amount != null && total > amount ? "The bills add up to more than the amount." : "All of it settles bills."}
        </span>
        {amount ? <Button size="sm" variant="ghost" onClick={() => onChange(autoAllocate(bills, amount))}>Oldest bills first</Button> : null}
      </div>
    </fieldset>
  );
}

// ---------- writing an entry ----------

export function EntryDialog({ open, kind: kind0, party: party0, entry, onClose, onSaved }: {
  open: boolean; kind?: Kind; party?: PartyRef | null; entry?: Entry | null; onClose: () => void; onSaved: (e: Entry) => void;
}) {
  const s = useSession();
  const formId = useId();
  // All companies together: a new entry asks which company it is for (this business first).
  const [co, setCo] = useState(s.workspaceId);
  const pick = s.together && !entry && !party0;
  const w = (path: string) => `/w/${co}${path}`;
  const office = s.can("receivables", "edit");
  const kinds: Kind[] = office ? ["receipt", "payment", "expense"] : ["receipt", "expense"];
  const [kind, setKind] = useState<Kind>(entry?.kind ?? kind0 ?? "receipt");
  const [party, setParty] = useState<PartyRef | null>(entry?.party ?? party0 ?? null);
  const [f, setF] = useState(() => init(entry));
  const [allocs, setAllocs] = useState<Alloc[]>([]);
  const [touched, setTouched] = useState(false);
  // The photo of a cheque, slip or bill, sent after the entry is saved. Its ID is made when it is
  // chosen, so Try again after a dropped connection stores one file.
  const [file, setFile] = useState<{ file: File; id: string } | null>(null);
  const [fileError, setFileError] = useState<string | null>(null);
  /** Saved, but the photo did not go: only the photo is sent again, never the entry. */
  const [savedNoFile, setSavedNoFile] = useState<Entry | null>(null);
  const pickRef = useRef<HTMLInputElement>(null);
  const cameraRef = useRef<HTMLInputElement>(null);
  /** The photo as made ready to send, kept so Try again sends exactly the same bytes. */
  const readyRef = useRef<{ id: string; ready: Prepared } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // After the photo did not go, the footer changes: put focus on Try again, not on the page.
  useEffect(() => {
    if (savedNoFile && !busy) document.querySelector<HTMLElement>("[data-entry-retry]")?.focus();
  }, [savedNoFile, busy]);
  const cfg = useLoad<MoneySettings>(open ? w("/money/settings") : null);
  const bills = useLoad<{ bills: (BillRow & { received_not_in_tally_paise?: number })[] }>(open && party && kind !== "expense" ? w(`/parties/${party.id}/bills`) : null);
  useEffect(() => {
    if (!open) return;
    setKind(entry?.kind ?? kind0 ?? "receipt");
    setParty(entry?.party ?? party0 ?? null);
    setF(init(entry));
    setAllocs((entry?.allocations ?? []).map((a) => ({ bill: a.bill, amount: (a.amount_paise / 100).toFixed(2) })));
    setTouched(!!entry);
    setFile(null);
    setFileError(null);
    setSavedNoFile(null);
    setError(null);
    setCo(s.workspaceId);
  }, [open, entry, kind0, party0]); // eslint-disable-line react-hooks/exhaustive-deps
  const side = kind === "payment" ? "payable" : "receivable";
  const own = new Set((entry?.allocations ?? []).map((a) => a.bill));
  const open_ = (bills.data?.bills ?? [])
    .filter((b) => b.side === side && b.bill)
    .map((b) => ({ bill: b.bill, left: b.pending_paise - (own.has(b.bill) ? 0 : b.received_not_in_tally_paise ?? 0), due: b.due_date, overdue: b.overdue_days }))
    .sort((a, b) => (a.due ?? "").localeCompare(b.due ?? ""));
  const amount = toPaise(f.amount);
  // Until the person edits bills by hand, follow the amount: oldest bills first.
  useEffect(() => {
    if (!touched && amount && open_.length) setAllocs(autoAllocate(open_, amount));
  }, [amount, bills.data, touched]); // eslint-disable-line react-hooks/exhaustive-deps

  const set = (k: keyof ReturnType<typeof init>) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));

  async function save(submit: boolean) {
    setError(null);
    if (!amount) return setError("Enter the amount.");
    if (kind !== "expense" && !party) return setError("Choose the party.");
    if (kind === "expense" && !f.expense_ledger) return setError("Choose what the expense was for.");
    const al = allocs.map((a) => ({ bill: a.bill, amount_paise: toPaise(a.amount) })).filter((a) => a.amount_paise);
    if (allocs.some((a) => a.amount && !toPaise(a.amount))) return setError("A bill amount is not valid.");
    const body: Record<string, unknown> = {
      entry_date: f.entry_date, amount_paise: amount, mode: f.mode, cash_bank_ledger: f.cash_bank_ledger || null,
      reference: f.reference || null, cheque_date: f.cheque_date || null, cheque_bank: f.cheque_bank || null, narration: f.narration || null,
      allocations: kind === "expense" ? [] : al, submit,
    };
    if (kind === "expense") body.expense_ledger = f.expense_ledger;
    else body.party_id = party!.id;
    setBusy(true);
    try {
      let out = entry
        ? await bridge.api<Entry>("PATCH", w(`/money/entries/${entry.id}`), { ...body, version: entry.version })
        : await bridge.api<Entry>("POST", w("/money/entries"), { ...body, kind, id: crypto.randomUUID() });
      if (file && !(await sendFile(out))) return;
      done(out);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  function done(out: Entry) {
    onClose();
    // Written for another company: open its Receipts & payments, where the entry now is.
    if (co !== s.workspaceId) s.openCompany(co, "receivables");
    else onSaved(out);
  }

  /** Send the chosen photo to the saved entry; false (and the entry kept as saved) when it did not go. */
  async function sendFile(out: Entry): Promise<boolean> {
    if (!file) return true;
    try {
      let ready = readyRef.current?.id === file.id ? readyRef.current.ready : null;
      if (!ready) {
        ready = await prepareFile(file.file, DEFAULT_LIMITS);
        readyRef.current = { id: file.id, ready };
      }
      await uploadFile(co, "money_entry", out.id, ready, file.id, null);
      return true;
    } catch (err) {
      setSavedNoFile(out);
      setError(`${out.label} is saved, but the photo was not attached. ${err instanceof PrepareError ? err.message : explain(err, "add")}`);
      return false;
    }
  }

  async function retryFile() {
    if (!savedNoFile) return;
    setBusy(true);
    setError(null);
    try {
      if (await sendFile(savedNoFile)) done(savedNoFile);
    } finally {
      setBusy(false);
    }
  }

  function choose(f: File | undefined) {
    setFileError(null);
    if (!f) return;
    const problem = checkChosen(f, DEFAULT_LIMITS, 0);
    if (problem) return setFileError(problem);
    setFile({ file: f, id: newClientId() });
  }

  const ledgers = cfg.data?.cash_bank_ledgers ?? [];
  const canAttach = s.can("attachments", "create") || co !== s.workspaceId;
  return (
    <Dialog open={open} size="lg" title={entry ? `Edit ${entry.label}` : `New ${KIND_NAME[kind].toLowerCase()}`} onClose={savedNoFile ? () => done(savedNoFile) : onClose}
      footer={savedNoFile ? (
        <>
          <Button onClick={() => done(savedNoFile)}>Close without the photo</Button>
          <Button variant="primary" icon="refresh" busy={busy} data-entry-retry onClick={() => void retryFile()}>Try again</Button>
        </>
      ) : (
        <>
          <Button onClick={onClose}>Cancel</Button>
          {!entry || entry.status === "draft" ? <Button busy={busy} onClick={() => save(false)}>Save as draft</Button> : null}
          <Button variant="primary" busy={busy} onClick={() => save(true)}>{entry && entry.status !== "draft" ? "Save" : "Save and send"}</Button>
        </>
      )}>
      <form id={formId} className="form" onSubmit={(e: FormEvent) => (e.preventDefault(), void (savedNoFile ? retryFile() : save(true)))}>
        {error ? <Banner tone={savedNoFile ? "warning" : "danger"}>{error}</Banner> : null}
        {pick ? (
          <Field label="Company" required hint="Which company's Tally this entry goes to.">
            {(p) => (
              <Select {...p} value={co} onChange={(e) => (setCo(e.target.value), setParty(null), setAllocs([]), setTouched(false), setF((x) => ({ ...x, cash_bank_ledger: "", expense_ledger: "" })))}>
                {(s.groupCompanies.some((c) => c.id === s.workspaceId) ? s.groupCompanies : [{ id: s.workspaceId, name: s.workspace.name }, ...s.groupCompanies]).map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            )}
          </Field>
        ) : null}
        {!entry ? <Segmented label="Kind of entry" value={kind} onChange={(k) => (setKind(k), setAllocs([]), setTouched(false))} options={kinds.map((k) => ({ id: k, label: KIND_NAME[k] }))} /> : null}
        {kind !== "expense" ? (
          <Field label={kind === "receipt" ? "Received from" : "Paid to"} required>{() => <PartyPicker ws={co} value={party} onChange={(p) => (setParty(p), setAllocs([]), setTouched(false))} autoFocus={!party} />}</Field>
        ) : (
          <Field label="Expense for (Tally ledger)" required>
            {(p) => (
              <Select {...p} value={f.expense_ledger} onChange={set("expense_ledger")}>
                <option value="">Choose</option>
                {cfg.data?.expense_ledgers.map((l) => <option key={l} value={l}>{l}</option>)}
              </Select>
            )}
          </Field>
        )}
        <div className="form-row">
          <Field label="Amount (₹)" required>{(p) => <TextInput {...p} inputMode="decimal" value={f.amount} onChange={set("amount")} className="input input-amount" />}</Field>
          <Field label="Date">{(p) => <TextInput {...p} type="date" max={todayIso()} value={f.entry_date} onChange={set("entry_date")} />}</Field>
          <Field label="How">
            {(p) => (
              <Select {...p} value={f.mode} onChange={set("mode")}>
                {Object.entries(MODE_NAME).map(([k, v]) => <option key={k} value={k}>{v}</option>)}
              </Select>
            )}
          </Field>
        </div>
        <div className="form-row">
          <Field label={kind === "receipt" ? "Into (cash or bank ledger)" : "From (cash or bank ledger)"} hint={!office ? "Leave it for the office if you are not sure." : undefined}>
            {(p) => (
              <Select {...p} value={f.cash_bank_ledger} onChange={set("cash_bank_ledger")}>
                <option value="">{f.mode === "cash" && cfg.data?.settings.default_cash_ledger ? `Default: ${cfg.data.settings.default_cash_ledger}` : "Office will choose"}</option>
                {ledgers.map((l) => <option key={l} value={l}>{l}</option>)}
              </Select>
            )}
          </Field>
          {f.mode !== "cash" ? <Field label={f.mode === "cheque" ? "Cheque number" : "Reference (UTR or UPI ID)"}>{(p) => <TextInput {...p} value={f.reference} maxLength={100} onChange={set("reference")} />}</Field> : null}
        </div>
        {f.mode === "cheque" ? (
          <div className="form-row">
            <Field label="Cheque date">{(p) => <TextInput {...p} type="date" value={f.cheque_date} onChange={set("cheque_date")} />}</Field>
            <Field label="Bank">{(p) => <TextInput {...p} value={f.cheque_bank} maxLength={100} onChange={set("cheque_bank")} />}</Field>
          </div>
        ) : null}
        {kind !== "expense" && party ? (
          bills.data && open_.length ? (
            <BillsEditor bills={open_} allocs={allocs} amount={amount} onChange={(a) => (setAllocs(a), setTouched(true))} />
          ) : bills.data ? (
            <p className="cell-sub">No pending bills in Tally for this party. The whole amount goes on account.</p>
          ) : null
        ) : null}
        <Field label="Note">{(p) => <TextInput {...p} value={f.narration} maxLength={500} onChange={set("narration")} />}</Field>
        {canAttach && !entry ? (
          <fieldset className="field entry-file">
            <legend className="field-label">Photo of cheque, slip or bill</legend>
            <div className="att-actions">
              <Button size="sm" icon="attachment" disabled={!!savedNoFile} onClick={() => pickRef.current?.click()}>{file ? "Choose another" : "Choose file"}</Button>
              <Button size="sm" icon="camera" className="att-camera" disabled={!!savedNoFile} onClick={() => cameraRef.current?.click()}>Take photo</Button>
              {file && !savedNoFile ? <Button size="sm" variant="ghost" onClick={() => setFile(null)}>Leave it out</Button> : null}
            </div>
            <input ref={pickRef} type="file" accept="image/*,application/pdf" hidden tabIndex={-1} aria-hidden onChange={(e) => (choose(e.target.files?.[0]), (e.target.value = ""))} />
            <input ref={cameraRef} type="file" accept="image/*" capture="environment" hidden tabIndex={-1} aria-hidden onChange={(e) => (choose(e.target.files?.[0]), (e.target.value = ""))} />
            {fileError ? <p className="field-error" role="alert"><Icon name="status-danger" size={16} />{fileError}</p>
              : <p className="field-hint">{file ? `${file.file.name} (${formatBytes(file.file.size)}). Photos are made smaller and their location details taken out before sending.` : "Optional. A photo up to 5 MB or a PDF up to 10 MB. More files can be added from the entry."}</p>}
          </fieldset>
        ) : null}
      </form>
    </Dialog>
  );
}

function init(e?: Entry | null) {
  return {
    amount: e ? (e.amount_paise / 100).toFixed(2) : "",
    entry_date: e?.entry_date ?? todayIso(),
    mode: e?.mode ?? "cash",
    cash_bank_ledger: e?.cash_bank_ledger ?? "",
    expense_ledger: e?.expense_ledger ?? "",
    reference: e?.reference ?? "",
    cheque_date: e?.cheque_date ?? "",
    cheque_bank: e?.cheque_bank ?? "",
    narration: e?.narration ?? "",
  };
}

// ---------- one entry ----------

export function EntryView({ id, onClose, onChanged }: { id: string | null; onClose: () => void; onChanged: () => void }) {
  const s = useSession();
  const e = useLoad<Entry>(id ? s.ws(`/money/entries/${id}`) : null);
  const [editing, setEditing] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const cfg = useLoad<MoneySettings>(id ? s.ws("/money/settings") : null);
  const tally = useLoad<{ link: { company_name: string | null } | null }>(confirming ? s.ws("/tally") : null);
  useEffect(() => (setError(null), setCancelling(false), setReason(""), setConfirming(false)), [id]);
  const d = e.data && e.data.id === id ? e.data : null;

  async function act(name: string, path: string, body: unknown = {}) {
    setBusy(name);
    setError(null);
    try {
      const out = await bridge.api<Entry | { ok: boolean }>("POST", s.ws(path), body);
      if ("id" in out) e.setData(out as Entry);
      else await e.reload();
      onChanged();
      return true;
    } catch (err) {
      setError((err as Error).message);
      return false;
    } finally {
      setBusy(null);
    }
  }

  const office = s.can("receivables", "edit");
  const mine = d?.created_by.id === s.me.user.id;
  const live = d?.push?.status === "queued" || d?.push?.status === "sent";
  const canEdit = !!d && !live && (d.status === "draft" || d.status === "submitted" || d.status === "checked") && (office || (mine && d.status !== "checked"));
  const needCheck = cfg.data?.settings.require_check ?? false;
  const canCheck = !!d && d.status === "submitted" && needCheck && s.can("receivables", "approve") && !mine;
  const canPush = !!d && !live && s.can("tally", "approve") && (d.status === "checked" || (d.status === "submitted" && !needCheck));

  return (
    <>
      <Dialog open={!!id && !editing} size="lg" title={d ? `${KIND_NAME[d.kind]} ${d.label}` : "Entry"} onClose={onClose}
        footer={d ? (
          <>
            {canEdit && !cancelling ? <Button variant="ghost" onClick={() => setCancelling(true)}>Cancel entry</Button> : null}
            <span style={{ flex: 1 }} />
            {canEdit ? <Button icon="edit" onClick={() => setEditing(true)}>Edit</Button> : null}
            {d.status === "draft" && (mine || office) ? <Button busy={busy === "submit"} onClick={() => act("submit", `/money/entries/${d.id}/submit`)}>Send</Button> : null}
            {canCheck ? <Button icon="approve" busy={busy === "check"} onClick={() => act("check", `/money/entries/${d.id}/check`)}>Mark checked</Button> : null}
            {live && d.push?.status === "queued" && s.can("tally", "approve") ? <Button busy={busy === "back"} onClick={() => act("back", `/tally/pushes/${d.push!.id}/cancel`)}>Take back</Button> : null}
            {canPush ? <Button variant="primary" icon="tally" busy={busy === "push"} onClick={() => setConfirming(true)}>{d.push?.status === "refused" ? "Push again" : "Push to Tally"}</Button> : null}
          </>
        ) : undefined}>
        {e.error ? <Banner tone="danger">{e.error}</Banner> : !d ? <Loading /> : (
          <div className="form">
            {error ? <Banner tone="danger">{error}</Banner> : null}
            {d.review_note ? <Banner tone="warning" title="Look at this before pushing">{d.review_note}</Banner> : null}
            {d.push?.status === "refused" ? (
              <Banner tone="danger" title="Tally did not accept this entry">
                <p>{d.push.explained}</p>
                <p className="cell-sub mono" style={{ marginTop: 4 }}>Tally said: {d.push.error}</p>
              </Banner>
            ) : null}
            {live ? <Banner tone="info">{d.push?.waits_for_ledger ? "The party's new ledger goes to Tally first; this entry follows right after." : "On its way to Tally. The Tally PC sends it within a few seconds when it is online."}</Banner> : null}
            {d.status === "pushed" ? (
              <Banner tone="success" title={d.in_tally_copy ? "In Tally" : "Pushed to Tally"}>
                Voucher {d.tally_voucher_number ?? ""}{d.in_tally_copy ? ", and seen in the latest copy of Tally." : ". It shows here as read back after the next sync."}
              </Banner>
            ) : null}
            <div className="entry-amount">
              <span className="num">{inr(d.amount_paise)}</span>
              <EntryState e={d} />
              {d.offline ? <Badge tone="info">Written offline</Badge> : null}
              <FilesBadge count={d.attachments_count} />
            </div>
            <dl className="kv">
              {d.party ? <><dt>{d.kind === "receipt" ? "From" : "To"}</dt><dd><PartyLink party={d.party} /></dd></> : null}
              {d.expense_ledger ? <><dt>Expense for</dt><dd>{d.expense_ledger}</dd></> : null}
              <dt>Date</dt><dd className="num">{dmy(d.entry_date)}</dd>
              <dt>How</dt><dd>{MODE_NAME[d.mode]}{d.reference ? ` · ${d.reference}` : ""}{d.cheque_date ? ` · dated ${dmy(d.cheque_date)}` : ""}{d.cheque_bank ? ` · ${d.cheque_bank}` : ""}</dd>
              <dt>{d.kind === "receipt" ? "Into" : "From"}</dt><dd>{d.cash_bank_ledger ?? <span className="muted">Not chosen yet</span>}</dd>
              {d.allocations?.length ? <><dt>Bills</dt><dd>{d.allocations.map((a) => `${a.bill} ${inr(a.amount_paise)}`).join(", ")}</dd></> : null}
              {d.narration ? <><dt>Note</dt><dd>{d.narration}</dd></> : null}
              <dt>Written by</dt><dd>{d.created_by.name} · {new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(d.created_at)}</dd>
              {d.collected_by ? <><dt>Cash with</dt><dd>{d.collected_by.name}{d.handover_id ? " (handed over)" : d.mode === "cash" ? " (not handed over yet)" : ""}</dd></> : null}
              {d.checked_by ? <><dt>Checked by</dt><dd>{d.checked_by.name}</dd></> : null}
              {d.cancel_reason ? <><dt>Cancelled</dt><dd>{d.cancel_reason}</dd></> : null}
            </dl>
            <Attachments kind="money_entry" targetId={d.id} onCount={(n) => { if (d.attachments_count != null && n !== d.attachments_count) void e.reload(); }} />
            {cancelling ? (
              <Card title="Cancel this entry">
                <div className="form">
                  <p className="muted">It stays in the list as cancelled, with your reason. It is never deleted.</p>
                  <Field label="Why" required>{(p) => <TextInput {...p} value={reason} onChange={(ev) => setReason(ev.target.value)} autoFocus />}</Field>
                  <div className="filters">
                    <Button variant="danger" busy={busy === "cancel"} onClick={async () => { if (await act("cancel", `/money/entries/${d.id}/cancel`, { reason })) setCancelling(false); }}>Cancel entry</Button>
                    <Button variant="ghost" onClick={() => setCancelling(false)}>Keep it</Button>
                  </div>
                </div>
              </Card>
            ) : null}
          </div>
        )}
      </Dialog>
      {d && canPush ? (
        <Dialog open={confirming} title="Send this entry to Tally?" onClose={() => setConfirming(false)}
          footer={<><Button variant="ghost" onClick={() => setConfirming(false)}>Cancel</Button><Button variant="primary" icon="tally" busy={busy === "push"} onClick={async () => { if (await act("push", `/money/entries/${d.id}/push`)) setConfirming(false); }}>Send to Tally</Button></>}>
          <div className="form">
            {error ? <Banner tone="danger">{error}</Banner> : null}
            <p>This is written in Tally exactly as below. Nothing is sent until you press Send to Tally.</p>
            <dl className="kv">
              <dt>Tally company</dt><dd>{tally.data ? (tally.data.link?.company_name ?? s.workspace.name) : <Loading />}</dd>
              <dt>Voucher type</dt><dd>{KIND_NAME[d.kind]}</dd>
              <dt>Date</dt><dd className="num">{dmy(d.entry_date)}</dd>
              {d.party ? <><dt>Party</dt><dd>{d.party.name}</dd></> : null}
              {d.expense_ledger ? <><dt>Expense ledger</dt><dd>{d.expense_ledger}</dd></> : null}
              <dt>Amount</dt><dd className="num">{inr(d.amount_paise)}</dd>
              <dt>{d.kind === "receipt" ? "Into" : "From"}</dt><dd>{d.cash_bank_ledger ?? <span className="muted">Not chosen yet</span>}</dd>
              <dt>Bills</dt><dd>{d.allocations?.length ? d.allocations.map((a) => `${a.bill} ${inr(a.amount_paise)}`).join(", ") : <span className="muted">On account (no bill)</span>}</dd>
              {d.narration ? <><dt>Narration</dt><dd>{d.narration}</dd></> : null}
            </dl>
          </div>
        </Dialog>
      ) : null}
      <EntryDialog open={editing} entry={d} onClose={() => setEditing(false)} onSaved={(x) => { e.setData(x); onChanged(); }} />
    </>
  );
}

// ---------- the list ----------

type Status = "to_push" | "to_check" | "in_tally_queue" | "open" | "pushed" | "cancelled" | "all";

export function EntriesTab() {
  const s = useSession();
  const pusher = s.can("tally", "approve");
  const [status, setStatus] = useState<Status>(pusher ? "to_push" : "open");
  const [kind, setKind] = useState("");
  const [q, setQ] = useState("");
  const [offset, setOffset] = useState(0);
  const [creating, setCreating] = useState<Kind | null>(null);
  const [viewing, setViewing] = useState<string | null>(null);
  const [settings, setSettings] = useState(false);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [status, kind, dq]);
  const list = useLoad<{ entries: Entry[]; total: number; total_paise: number; counts: { to_push: number; to_check: number; in_tally_queue: number; drafts: number }; require_check: boolean }>(
    s.ws(`/money/entries?status=${status}&kind=${kind}&q=${encodeURIComponent(dq)}&limit=50&offset=${offset}`),
  );
  // While something is on its way to Tally, look again every few seconds.
  const waiting = list.data?.counts.in_tally_queue ?? 0;
  useEffect(() => {
    if (!waiting) return;
    const t = setInterval(() => void list.reload(), 4000);
    return () => clearInterval(t);
  }, [waiting, list.reload]); // eslint-disable-line react-hooks/exhaustive-deps
  const c = list.data?.counts;
  const opts: { id: Status; label: string }[] = [
    ...(pusher ? [{ id: "to_push" as Status, label: `To push${c?.to_push ? ` (${c.to_push})` : ""}` }] : []),
    ...(list.data?.require_check && s.can("receivables", "approve") ? [{ id: "to_check" as Status, label: `To check${c?.to_check ? ` (${c.to_check})` : ""}` }] : []),
    { id: "open", label: "Not in Tally yet" },
    { id: "in_tally_queue", label: `Going to Tally${c?.in_tally_queue ? ` (${c.in_tally_queue})` : ""}` },
    { id: "pushed", label: "Pushed" },
    { id: "cancelled", label: "Cancelled" },
    { id: "all", label: "All" },
  ];
  return (
    <div className="form">
      <div className="toolbar">
        <div className="filters">
          {s.can("receivables", "create") ? <Button variant="primary" icon="receipt" onClick={() => setCreating("receipt")}>New receipt</Button> : null}
          {s.can("receivables", "edit") ? <Button icon="wallet" onClick={() => setCreating("payment")}>Payment made</Button> : null}
          {s.can("receivables", "create") ? <Button icon="note" onClick={() => setCreating("expense")}>Expense</Button> : null}
        </div>
        {pusher ? <Button variant="ghost" icon="tally" onClick={() => setSettings(true)}>How entries go to Tally</Button> : null}
      </div>
      <div className="toolbar">
        <Segmented label="Which entries" value={status} onChange={setStatus} options={opts} />
        <div className="filters">
          <label className="sr-only" htmlFor="e-kind">Kind</label>
          <Select id="e-kind" value={kind} onChange={(e) => setKind(e.target.value)}>
            <option value="">All kinds</option>
            <option value="receipt">Receipts</option>
            <option value="payment">Payments made</option>
            <option value="expense">Expenses</option>
          </Select>
        </div>
      </div>
      <SearchBox value={q} onChange={setQ} placeholder="Search party, reference or note" />
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.entries.length === 0 ? (
        <EmptyState icon="receipt" title={status === "to_push" ? "Nothing waiting to be pushed" : "No entries here"}>
          <p>Receipts, payments and expenses written in Vahikosha appear here. They go to Tally only when someone presses Push to Tally.</p>
        </EmptyState>
      ) : (
        <>
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Entry</th><th>Party or expense</th><th className="hide-sm">Date</th><th className="hide-sm">How</th><th className="num-col">Amount</th><th>State</th></tr></thead>
              <tbody>
                {list.data.entries.map((e) => (
                  <tr key={e.id} className="row-link" tabIndex={0} onClick={() => setViewing(e.id)} onKeyDown={(k) => k.key === "Enter" && setViewing(e.id)}>
                    <td><span className="cell-main mono">{e.label}</span><div className="cell-sub">{KIND_NAME[e.kind]}</div></td>
                    <td>
                      <div className="cell-main">{e.party?.name ?? e.expense_ledger}</div>
                      <div className="cell-sub">{e.created_by.name}{e.offline ? " · offline" : ""}{e.review_note ? " · needs a look" : ""}</div>
                    </td>
                    <td className="num hide-sm">{dmy(e.entry_date)}</td>
                    <td className="hide-sm">{MODE_NAME[e.mode]}</td>
                    <td className="num num-col">{rupees(e.amount_paise)}</td>
                    <td><EntryState e={e} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <Pager offset={offset} limit={50} total={list.data.total} onChange={setOffset} />
        </>
      )}
      <EntryDialog open={!!creating} kind={creating ?? undefined} onClose={() => setCreating(null)} onSaved={(e) => { void list.reload(); setViewing(e.id); }} />
      <EntryView id={viewing} onClose={() => setViewing(null)} onChanged={() => void list.reload()} />
      <SettingsDialog open={settings} onClose={() => setSettings(false)} />
    </div>
  );
}

function SettingsDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const s = useSession();
  const cfg = useLoad<MoneySettings>(open ? s.ws("/money/settings") : null);
  const [f, setF] = useState<MoneySettings["settings"] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (cfg.data) setF(cfg.data.settings);
  }, [cfg.data]);
  const owner = s.workspace.role_code === "owner";
  async function save() {
    if (!f) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("PUT", s.ws("/money/settings"), f);
      onClose();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  const sel = (k: keyof MoneySettings["settings"], opts: string[], label: string, hint?: string) => (
    <Field label={label} hint={hint}>
      {(p) => (
        <Select {...p} value={String(f?.[k] ?? "")} onChange={(e) => setF((x) => (x ? { ...x, [k]: e.target.value || null } : x))}>
          {k === "default_cash_ledger" ? <option value="">None</option> : null}
          {opts.map((o) => <option key={o} value={o}>{o}</option>)}
        </Select>
      )}
    </Field>
  );
  return (
    <Dialog open={open} title="How entries go to Tally" onClose={onClose} footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} onClick={save}>Save</Button></>}>
      {!cfg.data || !f ? <Loading /> : (
        <div className="form">
          {error ? <Banner tone="danger">{error}</Banner> : null}
          {sel("receipt_voucher_type", cfg.data.receipt_voucher_types, "Receipts become")}
          {sel("payment_voucher_type", cfg.data.payment_voucher_types, "Payments made become")}
          {sel("expense_voucher_type", cfg.data.payment_voucher_types, "Expenses become")}
          {sel("default_cash_ledger", cfg.data.cash_bank_ledgers, "Cash goes into", "Used for cash receipts when nobody chose a ledger.")}
          <label className="check">
            <input type="checkbox" checked={f.require_check} disabled={!owner} onChange={(e) => setF({ ...f, require_check: e.target.checked })} />
            <span>A second person checks each entry before the Push button appears{!owner ? " (only the Owner can change this)" : ""}</span>
          </label>
          <p className="cell-sub">Who can press Push to Tally is set in Roles (Tally: approve). By default the Owner and Accountants can.</p>
        </div>
      )}
    </Dialog>
  );
}

// ---------- cash with collectors ----------

type CashPerson = { user: { id: string; name: string }; held_paise: number; entries: number; since: string };

export function CashTab() {
  const s = useSession();
  const cash = useLoad<{ people: CashPerson[]; handovers: { id: string; at: number; from: string; to: string; amount_paise: number; entries: number; note: string | null }[] }>(s.ws("/money/cash"));
  const [taking, setTaking] = useState<CashPerson | null>(null);
  return (
    <div className="form">
      <p className="muted">Cash receipts collected in the field, less cash expenses paid from them, until the cash is handed over at the office.</p>
      {cash.error ? <Banner tone="danger">{cash.error}</Banner> : !cash.data ? <Loading /> : cash.data.people.length === 0 ? (
        <EmptyState icon="wallet" title="No cash waiting to be handed over" />
      ) : (
        <div className="grid-cards">
          {cash.data.people.map((p) => (
            <Card key={p.user.id}>
              <div className="stat">
                <span className="stat-head"><Icon name="wallet" size={16} /> {p.user.name}</span>
                <span className="stat-value num">{inr(p.held_paise)}</span>
                <span className="cell-sub">{p.entries} entr{p.entries === 1 ? "y" : "ies"} since {dmy(p.since)}</span>
                {s.can("receivables", "edit") && p.user.id !== s.me.user.id ? <div><Button size="sm" onClick={() => setTaking(p)}>Record handover</Button></div> : null}
              </div>
            </Card>
          ))}
        </div>
      )}
      {cash.data?.handovers.length ? (
        <Card title="Handed over">
          <ul className="plain-list rank-list">
            {cash.data.handovers.map((h) => (
              <li key={h.id}>
                <div>
                  <div className="cell-main">{h.from} to {h.to}</div>
                  <div className="cell-sub">{new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(h.at)} · {h.entries} entries{h.note ? ` · ${h.note}` : ""}</div>
                </div>
                <span className="num cell-main">{inr(h.amount_paise)}</span>
              </li>
            ))}
          </ul>
        </Card>
      ) : null}
      <HandoverDialog person={taking} onClose={() => setTaking(null)} onDone={() => void cash.reload()} />
    </div>
  );
}

function HandoverDialog({ person, onClose, onDone }: { person: CashPerson | null; onClose: () => void; onDone: () => void }) {
  const s = useSession();
  const list = useLoad<{ entries: Entry[] }>(person ? s.ws(`/money/entries?status=all&limit=500`) : null);
  const rows = (list.data?.entries ?? []).filter((e) => person && e.collected_by?.id === person.user.id && e.mode === "cash" && !e.handover_id && e.status !== "cancelled" && e.kind !== "payment");
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => setPicked(new Set(rows.map((r) => r.id))), [list.data]); // eslint-disable-line react-hooks/exhaustive-deps
  const total = rows.filter((r) => picked.has(r.id)).reduce((t, r) => t + (r.kind === "receipt" ? r.amount_paise : -r.amount_paise), 0);
  async function save() {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws("/money/handovers"), { from_user: person!.user.id, entry_ids: [...picked], note: note || null });
      onDone();
      onClose();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={!!person} title={`Cash from ${person?.user.name ?? ""}`} onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" busy={busy} disabled={total <= 0} onClick={save}>Received {inr(Math.max(0, total))}</Button></>}>
      {!list.data ? <Loading /> : (
        <div className="form">
          {error ? <Banner tone="danger">{error}</Banner> : null}
          <p className="muted">Tick the entries whose cash you counted. Expenses paid from the cash are taken off.</p>
          <ul className="plain-list">
            {rows.map((r) => (
              <li key={r.id}>
                <label className="check">
                  <input type="checkbox" checked={picked.has(r.id)} onChange={(e) => setPicked((p) => { const n = new Set(p); if (e.target.checked) n.add(r.id); else n.delete(r.id); return n; })} />
                  <span><span className="mono">{r.label}</span> {r.party?.name ?? r.expense_ledger} · {dmy(r.entry_date)} · <span className="num">{r.kind === "expense" ? "−" : ""}{inr(r.amount_paise)}</span></span>
                </label>
              </li>
            ))}
          </ul>
          <Field label="Note">{(p) => <TextInput {...p} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
        </div>
      )}
    </Dialog>
  );
}

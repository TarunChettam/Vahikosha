// Working with no signal: write receipts and follow-up notes for your own parties. They are kept
// encrypted on this phone and sent the next time it reaches Vahikosha.

import { FormEvent, useEffect, useMemo, useState } from "react";
import { Badge, Banner, Button, Card, EmptyState, Field, Icon, Loading, PageHeader, Select, TextInput } from "../ui/kit";
import { SearchBox } from "../ui/list";
import { dmy, rupees } from "../ui/money";
import { autoAllocate } from "../shell/pages/money/Entries";
import { inr, toPaise, todayIso } from "../shell/pages/money/shared";
import { addToOutbox, load, OfflineData, PackParty, removeFromOutbox } from "./store";

export function OfflineDesk({ onBack, backLabel }: { onBack?: () => void; backLabel?: string }) {
  const [data, setData] = useState<OfflineData | null>(null);
  const [q, setQ] = useState("");
  const [party, setParty] = useState<PackParty | null>(null);
  const [mode, setMode] = useState<"receipt" | "note">("receipt");
  const reload = () => load().then(setData);
  useEffect(() => void reload(), []);

  const list = useMemo(() => {
    const t = q.trim().toLowerCase();
    return (data?.pack?.parties ?? []).filter((p) => !t || p.name.toLowerCase().includes(t) || (p.phone ?? "").includes(t)).slice(0, 60);
  }, [data, q]);

  if (!data) return <Loading label="Opening offline work" />;
  const pack = data.pack;
  return (
    <div className="page">
      <PageHeader
        title="Working offline"
        subtitle={pack ? `${pack.workspace_name} · parties and bills as of ${new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(pack.made_at)}` : undefined}
        actions={onBack ? <Button icon="back" onClick={onBack}>{backLabel ?? "Back"}</Button> : undefined}
      />
      <Banner tone="info" title="No signal needed">
        What you write here is kept on this phone, locked with your password, and sent to Vahikosha as soon as the phone is back online and you are signed in. Nothing goes to Tally from here.
      </Banner>
      {data.outbox.length ? <Outbox data={data} onChange={reload} /> : null}
      {!pack ? (
        <EmptyState icon="offline" title="Nothing saved for offline work yet">
          <p>Open Vahikosha once while online and signed in. Your parties and their bills are then kept on this phone.</p>
        </EmptyState>
      ) : party ? (
        <Card title={party.name} actions={<Button size="sm" variant="ghost" onClick={() => setParty(null)}>Other party</Button>}>
          <div className="form">
            <div className="filters">
              <Button size="sm" variant={mode === "receipt" ? "primary" : "secondary"} icon="receipt" onClick={() => setMode("receipt")}>Payment received</Button>
              <Button size="sm" variant={mode === "note" ? "primary" : "secondary"} icon="note" onClick={() => setMode("note")}>Note or promise</Button>
              {party.phone ? <a className="btn btn-ghost btn-sm" href={`tel:${party.phone.replace(/[^\d+]/g, "")}`}><Icon name="phone" size={16} /> <span>Call</span></a> : null}
            </div>
            {mode === "receipt" ? (
              <ReceiptForm party={party} workspaceId={pack.workspace_id} cash={pack.default_cash_ledger} onSaved={() => { setParty(null); void reload(); }} />
            ) : (
              <NoteForm party={party} workspaceId={pack.workspace_id} onSaved={() => { setParty(null); void reload(); }} />
            )}
          </div>
        </Card>
      ) : (
        <>
          <SearchBox value={q} onChange={setQ} placeholder="Find your party" />
          <ul className="fu-list">
            {list.map((p) => {
              const due = p.bills.reduce((t, b) => t + b.pending_paise, 0);
              return (
                <li key={p.id} className="fu-row row-link" tabIndex={0} onClick={() => setParty(p)} onKeyDown={(e) => e.key === "Enter" && setParty(p)}>
                  <div className="fu-main">
                    <span className="cell-main">{p.name}</span>
                    <span className="cell-sub">{p.bills.length ? `${p.bills.length} bill${p.bills.length > 1 ? "s" : ""} pending` : "Nothing pending"}</span>
                  </div>
                  <span className="num cell-main">{due ? inr(due) : ""}</span>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}

function Outbox({ data, onChange }: { data: OfflineData; onChange: () => void }) {
  const waiting = data.outbox.filter((x) => !x.error);
  const refused = data.outbox.filter((x) => x.error);
  return (
    <Card title={`Waiting to be sent (${data.outbox.length})`}>
      <ul className="plain-list rank-list">
        {[...refused, ...waiting].map((x) => (
          <li key={x.id}>
            <div>
              <div className="cell-main">{x.type === "receipt" ? "Receipt" : "Note"} · {x.party.name}</div>
              <div className="cell-sub">{new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(x.created_at)}{x.error ? "" : " · will be sent when online"}</div>
              {x.error ? <div className="cell-sub" style={{ color: "var(--vk-color-danger)" }}>Vahikosha did not accept it: {x.error}</div> : null}
            </div>
            <div className="fu-actions">
              {x.type === "receipt" ? <span className="num cell-main">{inr(Number(x.body.amount_paise ?? 0))}</span> : null}
              {x.error ? <Button size="sm" variant="ghost" onClick={async () => { await removeFromOutbox(x.id); onChange(); }}>Remove</Button> : <Badge tone="info">Saved</Badge>}
            </div>
          </li>
        ))}
      </ul>
    </Card>
  );
}

function ReceiptForm({ party, workspaceId, cash, onSaved }: { party: PackParty; workspaceId: string; cash: string | null; onSaved: () => void }) {
  const [amount, setAmount] = useState("");
  const [mode, setMode] = useState("cash");
  const [reference, setReference] = useState("");
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const bills = [...party.bills].sort((a, b) => (a.due_date ?? "").localeCompare(b.due_date ?? "")).map((b) => ({ bill: b.bill, left: b.pending_paise }));
  const paise = toPaise(amount);
  const allocs = paise ? autoAllocate(bills.filter((b) => b.bill), paise) : [];

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!paise) return setError("Enter the amount received.");
    await addToOutbox({
      id: crypto.randomUUID(),
      type: "receipt",
      workspace_id: workspaceId,
      party: { id: party.id, name: party.name },
      created_at: Date.now(),
      body: {
        kind: "receipt", party_id: party.id, amount_paise: paise, mode, entry_date: todayIso(), submit: true,
        reference: reference || null, narration: note || null, cash_bank_ledger: mode === "cash" ? cash : null,
        allocations: allocs.map((a) => ({ bill: a.bill, amount_paise: toPaise(a.amount) })),
      },
    });
    onSaved();
  }

  return (
    <form className="form" onSubmit={submit}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <div className="form-row">
        <Field label="Amount received (₹)" required>{(p) => <TextInput {...p} className="input input-amount" inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} autoFocus />}</Field>
        <Field label="How">
          {(p) => (
            <Select {...p} value={mode} onChange={(e) => setMode(e.target.value)}>
              <option value="cash">Cash</option>
              <option value="cheque">Cheque</option>
              <option value="upi">UPI</option>
              <option value="bank">Bank transfer</option>
            </Select>
          )}
        </Field>
      </div>
      {mode !== "cash" ? <Field label={mode === "cheque" ? "Cheque number" : "Reference"}>{(p) => <TextInput {...p} value={reference} onChange={(e) => setReference(e.target.value)} />}</Field> : null}
      {party.bills.length ? (
        <div className="cell-sub">
          {allocs.length ? <>Settles {allocs.map((a) => `${a.bill} ${inr(toPaise(a.amount) ?? 0)}`).join(", ")} (oldest bills first). The office can change this.</> : <>Pending: {party.bills.map((b) => `${b.bill || "on account"} ₹${rupees(b.pending_paise)}${b.due_date ? ` due ${dmy(b.due_date)}` : ""}`).join(", ")}</>}
        </div>
      ) : null}
      <Field label="Note">{(p) => <TextInput {...p} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
      <div><Button type="submit" variant="primary" icon="approve">Save on this phone</Button></div>
    </form>
  );
}

function NoteForm({ party, workspaceId, onSaved }: { party: PackParty; workspaceId: string; onSaved: () => void }) {
  const [kind, setKind] = useState<"visit" | "call" | "promise">("visit");
  const [note, setNote] = useState("");
  const [next, setNext] = useState("");
  const [amount, setAmount] = useState("");
  const [date, setDate] = useState("");
  const [error, setError] = useState<string | null>(null);
  async function submit(e: FormEvent) {
    e.preventDefault();
    const body: Record<string, unknown> = { party_id: party.id, kind, note: note || null };
    if (kind === "promise") {
      const p = toPaise(amount);
      if (!p || !date) return setError("Enter the amount and the date they promised.");
      Object.assign(body, { promise_paise: p, promise_date: date });
    } else {
      if (!note.trim() && !next) return setError("Write a note or choose the next date.");
      body.next_date = next || null;
    }
    await addToOutbox({ id: crypto.randomUUID(), type: "follow_up", workspace_id: workspaceId, party: { id: party.id, name: party.name }, created_at: Date.now(), body });
    onSaved();
  }
  return (
    <form className="form" onSubmit={submit}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <Field label="What happened">
        {(p) => (
          <Select {...p} value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
            <option value="visit">Visit</option>
            <option value="call">Call</option>
            <option value="promise">Promise to pay</option>
          </Select>
        )}
      </Field>
      {kind === "promise" ? (
        <div className="form-row">
          <Field label="Amount promised (₹)" required>{(p) => <TextInput {...p} inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} />}</Field>
          <Field label="By date" required>{(p) => <TextInput {...p} type="date" min={todayIso()} value={date} onChange={(e) => setDate(e.target.value)} />}</Field>
        </div>
      ) : (
        <Field label="Next visit or call on">{(p) => <TextInput {...p} type="date" min={todayIso()} value={next} onChange={(e) => setNext(e.target.value)} />}</Field>
      )}
      <Field label="Note">{(p) => <textarea {...p} className="input textarea" rows={3} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
      <div><Button type="submit" variant="primary" icon="approve">Save on this phone</Button></div>
    </form>
  );
}

/** Unlock offline work with the password, when there is no signal to sign in. */
export function OfflineUnlock({ login, onUnlocked, onBack, unlock }: { login: string; onUnlocked: () => void; onBack: () => void; unlock: (login: string, password: string) => Promise<boolean> }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <div className="page" style={{ maxWidth: 480, paddingTop: 48 }}>
      <PageHeader title="Work offline" subtitle={`Signed in last as ${login}`} />
      <form className="form" onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        const ok = await unlock(login, password).catch(() => false);
        setBusy(false);
        if (ok) onUnlocked();
        else setError("That password does not open the offline work on this phone.");
      }}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Your password">{(p) => <TextInput {...p} type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} autoFocus />}</Field>
        <div className="filters">
          <Button type="submit" variant="primary" busy={busy}>Open offline work</Button>
          <Button variant="ghost" onClick={onBack}>Back</Button>
        </div>
      </form>
    </div>
  );
}

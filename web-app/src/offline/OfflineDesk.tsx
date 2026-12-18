// Working with no signal: write receipts and follow-up notes for your own parties, record today's
// visits (check-in and outcome), and look up products, stock and prices. Everything is kept encrypted on this phone; what is written here is
// sent the next time it reaches Vahikosha.

import { FormEvent, useEffect, useMemo, useState } from "react";
import { Badge, Banner, Button, Card, EmptyState, Field, Icon, Loading, PageHeader, Select, Tabs, TextInput } from "../ui/kit";
import { SearchBox, useDebounced } from "../ui/list";
import { dmy, qty, rupees } from "../ui/money";
import { autoAllocate } from "../shell/pages/money/Entries";
import { inr, toPaise, todayIso } from "../shell/pages/money/shared";
import { addToOutbox, CataloguePack, CatProduct, currentLogin, getThumb, hasData, isUnlocked, load, lockedCount, unlock, unlockedFor, OfflineData, offlinePrice, OutboxItem, PackParty, removeFromOutbox, removeVisitItems, unlockOld } from "./store";
import { cleared, followers, sendMineAnyway, waitingOnRefused } from "./outbox";
import { OfflineSales } from "./OfflineSales";
import { OfflineVisits } from "./OfflineVisits";
import { AddOfflinePhoto } from "./OfflinePhotos";
import { OfflinePurchases } from "./OfflinePurchases";
import { isPhoto, salesTarget } from "./photos";

export type DeskView = "visits" | "parties" | "sales" | "catalogue" | "purchases";

export function OfflineDesk({ onBack, backLabel, login, initialView }: { onBack?: () => void; backLabel?: string; login?: string | null; initialView?: DeskView }) {
  const [data, setData] = useState<OfflineData | null>(null);
  // Saved work that is locked (the key goes at sign-out): never shown as "nothing saved".
  const [locked, setLocked] = useState<boolean | null>(null);
  const [q, setQ] = useState("");
  const [party, setParty] = useState<PackParty | null>(null);
  const [mode, setMode] = useState<"receipt" | "note">("receipt");
  const [view, setView] = useState<DeskView>(initialView ?? "visits");
  const [fixing, setFixing] = useState<OutboxItem | null>(null);
  const reload = async () => {
    const open = login ? await unlockedFor(login) : await isUnlocked();
    const saved = !open && (await hasData(login ?? (await currentLogin())));
    setLocked(saved);
    setData(open ? await load() : { pack: null, outbox: [] });
  };
  useEffect(() => void reload(), []);
  // Refresh now and then: the outbox empties itself in the background when the phone is online.
  useEffect(() => {
    const t = setInterval(() => void reload(), 15_000);
    return () => clearInterval(t);
  }, []);

  const list = useMemo(() => {
    const t = q.trim().toLowerCase();
    return (data?.pack?.parties ?? []).filter((p) => !t || p.name.toLowerCase().includes(t) || (p.phone ?? "").includes(t)).slice(0, 60);
  }, [data, q]);

  if (!data || locked === null) return <Loading label="Opening offline work" />;
  if (locked && login) {
    return (
      <div className="page">
        <PageHeader title="Working offline" actions={onBack ? <Button icon="back" onClick={onBack}>{backLabel ?? "Back"}</Button> : undefined} />
        <Banner tone="warning" title="Locked: enter your password to see saved work">
          Work saved on this phone is kept, locked with your password. Nothing has been lost.
        </Banner>
        <PasswordUnlock login={login} label="Open saved work" onOpened={() => void reload()} />
      </div>
    );
  }
  const pack = data.pack;
  const cat = data.catalogue ?? null;
  const sales = data.sales ?? null;
  const visits = data.visits ?? null;
  const tabs = [
    visits ? { id: "visits" as const, label: "Today's visits", icon: "visit" as const } : null,
    pack ? { id: "parties" as const, label: "My parties", icon: "parties" as const } : null,
    sales ? { id: "sales" as const, label: "Orders and returns", icon: "sales-order" as const } : null,
    cat ? { id: "catalogue" as const, label: "Products and prices", icon: "inventory" as const } : null,
    data.purchase_scan ? { id: "purchases" as const, label: "Supplier bills", icon: "purchase" as const } : null,
  ].filter((t) => t !== null);
  const shownView = fixing ? "sales" : tabs.some((t) => t.id === view) ? view : tabs[0]?.id ?? "parties";
  const showCatalogue = !!cat && shownView === "catalogue";
  return (
    <div className="page">
      <PageHeader
        title="Working offline"
        subtitle={shownView === "visits" && visits ? `Today's visits: plan as of ${when(visits.made_at)}` : pack ? `${pack.workspace_name} · parties and bills as of ${when(pack.made_at)}` : sales ? `Orders and returns: prices and stock as of ${when(sales.made_at)}` : cat ? `Products and prices as of ${when(cat.made_at)}` : undefined}
        actions={onBack ? <Button icon="back" onClick={onBack}>{backLabel ?? "Back"}</Button> : undefined}
      />
      <Banner tone="info" title="No signal needed">
        What you write here is kept on this phone, locked with your password, and sent to Vahikosha as soon as the phone is back online and you are signed in. Nothing goes to Tally from here.
      </Banner>
      <LockedWork onChange={reload} />
      {data.outbox.length || data.sent?.length ? <Outbox data={data} onChange={reload} onFix={sales ? (x) => (setFixing(x), setView("sales")) : undefined} /> : null}
      {tabs.length > 1 && !fixing ? <Tabs tabs={tabs} value={shownView} onChange={setView} label="Offline" /> : null}
      {shownView === "visits" && visits ? (
        <OfflineVisits data={data} onChange={reload} />
      ) : shownView === "sales" && sales ? (
        <OfflineSales key={fixing?.id ?? "new"} pack={sales} editing={fixing} onDone={() => (setFixing(null), void reload())} />
      ) : showCatalogue ? (
        <OfflineCatalogue cat={cat} />
      ) : shownView === "purchases" && data.purchase_scan ? (
        <OfflinePurchases place={data.purchase_scan} onSaved={() => void reload()} />
      ) : !pack ? (
        <EmptyState icon="offline" title="Nothing saved for offline work yet">
          <p>Open Vahikosha once while online and signed in. Your parties, their bills, your visit plan, and for orders your products and prices are then kept on this phone.</p>
        </EmptyState>
      ) : party ? (
        <Card title={party.name} actions={<Button size="sm" variant="ghost" onClick={() => setParty(null)}>Other party</Button>}>
          <div className="form">
            <div className="filters">
              <Button size="sm" variant={mode === "receipt" ? "primary" : "secondary"} icon="receipt" onClick={() => setMode("receipt")}>Payment received</Button>
              <Button size="sm" variant={mode === "note" ? "primary" : "secondary"} icon="note" onClick={() => setMode("note")}>Note or promise</Button>
              {party.phone ? <a className="btn btn-ghost btn-sm" href={`tel:${party.phone.replace(/[^\d+]/g, "")}`}><Icon name="phone" size={16} /> <span>Call</span></a> : null}
            </div>
            {party.other_companies?.length ? (
              <p className="cell-sub">
                In your other companies:{" "}
                {party.other_companies.map((o) => `${o.company}: they owe ${inr(o.receivable_paise)}${o.payable_paise ? `, you owe them ${inr(o.payable_paise)}` : ""}`).join(" · ")}
              </p>
            ) : null}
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
                    <span className="cell-sub">{p.bills.length ? `${p.bills.length} bill${p.bills.length > 1 ? "s" : ""} pending` : "Nothing pending"}{p.other_companies?.length ? ` · also in ${p.other_companies.map((o) => o.company).join(", ")}` : ""}</span>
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

const when = (ms: number) => new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(ms);

const STOCK_WORD: Record<CatProduct["stock"], string> = { ok: "In stock", low: "Low stock", out: "Out of stock", none: "Not in Tally" };

/** Products, stock and prices with no signal. The price shown is for the party picked, worked
 *  out the same way as online; stock is as of the time shown. */
function OfflineCatalogue({ cat }: { cat: CataloguePack }) {
  const [q, setQ] = useState("");
  const dq = useDebounced(q, 150);
  const [partyId, setPartyId] = useState("");
  const shown = useMemo(() => {
    const t = dq.trim().toLowerCase();
    return cat.products
      .filter((p) => !t || [p.name, p.brand, p.category, p.barcode, ...p.other_names].some((x) => x?.toLowerCase().includes(t)))
      .slice(0, 80);
  }, [cat, dq]);
  return (
    <div className="stack">
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Find a product, other name or barcode" />
        {cat.sees_prices && cat.parties?.length ? (
          <label className="inline-field">
            Price for
            <select className="input" value={partyId} onChange={(e) => setPartyId(e.target.value)}>
              <option value="">Default price list</option>
              {cat.parties.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select>
          </label>
        ) : null}
      </div>
      <p className="cell-sub">{cat.products.length} products · stock as of {when(cat.made_at)}. Check stock again before promising a delivery.</p>
      <ul className="cat-list">
        {shown.map((p) => {
          const price = cat.sees_prices ? offlinePrice(cat, p.id, partyId || null) : null;
          return (
            <li key={p.id} className="cat-row">
              <Thumb id={p.image_id} />
              <div className="cat-main">
                <span className="cell-main">{p.name}</span>
                <span className="cell-sub">{[p.brand, p.pack_size, p.mrp_paise != null ? `MRP ${inr(p.mrp_paise)}` : null].filter(Boolean).join(" · ")}</span>
                <span className="cell-sub">
                  <Badge tone={p.stock === "out" ? "danger" : p.stock === "low" ? "warning" : p.stock === "ok" ? "success" : undefined}>{STOCK_WORD[p.stock]}</Badge>
                  {p.qty != null && p.stock !== "none" ? <span className="num"> {qty(p.qty, p.unit)}</span> : null}
                </span>
              </div>
              {cat.sees_prices ? (
                <div className="cat-price">
                  {price ? <><span className="num cell-main">{inr(price.price_paise)}</span><span className="cell-sub">{price.gst_mode === "with" ? "with GST" : "+ GST"} · {price.from}</span></> : <span className="cell-sub">No price</span>}
                </div>
              ) : null}
            </li>
          );
        })}
      </ul>
      {shown.length === 80 ? <p className="cell-sub">Showing the first 80. Type more to narrow it.</p> : null}
    </div>
  );
}

function Thumb({ id }: { id: string | null }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!id) return;
    let u: string | null = null;
    let live = true;
    void getThumb(id).then((b) => {
      if (!b || !live) return;
      u = URL.createObjectURL(b);
      setUrl(u);
    });
    return () => {
      live = false;
      if (u) URL.revokeObjectURL(u);
    };
  }, [id]);
  return <span className="cat-thumb">{url ? <img src={url} alt="" /> : <Icon name="inventory" size={20} />}</span>;
}

const TYPE_WORD: Record<OutboxItem["type"], string> = { receipt: "Receipt", follow_up: "Note", sales_doc: "Order", visit: "Visit check-in", visit_change: "Visit outcome", photo: "Photo", purchase_bill: "Supplier bill", purchase_read: "Read supplier bill" };
const isVisit = (x: OutboxItem) => x.type === "visit" || x.type === "visit_change";
const itemWord = (x: OutboxItem) => (x.type === "sales_doc" ? (x.kind === "return" ? "Return request" : "Order") : x.type === "photo" ? x.summary ?? "Photo" : TYPE_WORD[x.type]);

/** What is waiting to be sent, oldest first; refused items stay, with the server's reason, until
 *  the person fixes, retries or removes them. Then what was sent lately, with its number. */
function Outbox({ data, onChange, onFix }: { data: OfflineData; onChange: () => void; onFix?: (x: OutboxItem) => void }) {
  const items = [...data.outbox].sort((a, b) => a.created_at - b.created_at);
  const refused = items.filter((x) => x.error);
  const waiting = items.filter((x) => !x.error);
  const held = waitingOnRefused(items);
  const remove = async (x: OutboxItem) => {
    const after = followers(data.outbox, x.id).slice(1).map((id) => data.outbox.find((y) => y.id === id)).filter((y): y is OutboxItem => !!y);
    const photos = after.filter(isPhoto).length;
    const n = after.filter((y) => y.type === "visit_change").length;
    const pageWord = x.type === "purchase_bill" ? "page" : "photo";
    const also = [
      n ? ` The ${n} later change${n === 1 ? "" : "s"} to this visit will be removed too.` : "",
      photos ? ` The ${photos} ${pageWord}${photos === 1 ? "" : "s"} waiting with it will be removed too.` : "",
    ].join("");
    if (!window.confirm(`Remove this ${itemWord(x).toLowerCase()} for ${x.party.name} from the phone? It has not reached Vahikosha and cannot be brought back.${also}`)) return;
    if (isVisit(x)) await removeVisitItems(x.id);
    else await removeFromOutbox(x.id);
    onChange();
  };
  const fmt = (ms: number) => new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(ms);
  return (
    <Card title={`Waiting to be sent (${data.outbox.length})`}>
      {data.outbox.length ? (
        <ul className="plain-list rank-list">
          {[...refused, ...waiting].map((x) => (
            <li key={x.id}>
              <div>
                <div className="cell-main">{itemWord(x)} · {x.party.name}{x.summary ? ` · ${x.summary}` : ""}</div>
                <div className="cell-sub">
                  Written {fmt(x.created_at)}
                  {x.type === "sales_doc" ? " · number given when sent" : ""}
                  {!x.error && held.has(x.id) ? ` · waits for the ${isPhoto(x) ? "item it belongs to" : x.type === "purchase_read" ? "page" : "visit item"} above to be accepted` : !x.error && x.type === "purchase_read" ? " · the bill is read once all its pages are sent" : !x.error && x.after && data.outbox.some((y) => y.id === x.after) ? " · will be sent after the item it belongs to" : !x.error ? " · will be sent when online" : ""}
                </div>
                {!x.error && x.last_problem ? <div className="cell-sub">Not sent yet ({x.attempts ?? 1} tr{(x.attempts ?? 1) === 1 ? "y" : "ies"}): {x.last_problem}{x.next_at ? ` Next try after ${fmt(x.next_at)}.` : ""}</div> : null}
                {x.error ? <div className="cell-sub" style={{ color: "var(--vk-color-danger)" }}>{x.error_code === "photo_unreadable" ? x.error : `Vahikosha did not accept it: ${x.error}`}</div> : null}
                {x.type === "sales_doc" ? (() => { const t = salesTarget(x); return t ? <AddOfflinePhoto compact target={t} outbox={data.outbox} onSaved={onChange} /> : null; })() : null}
              </div>
              <div className="fu-actions">
                {x.type === "receipt" ? <span className="num cell-main">{inr(Number(x.body.amount_paise ?? 0))}</span> : null}
                {x.error ? (
                  <>
                    {x.type === "sales_doc" && onFix && x.draft ? <Button size="sm" onClick={() => onFix(x)}>Fix</Button> : null}
                    {x.type === "visit_change" && x.error_code === "conflict" && !/cancelled/i.test(x.error ?? "") ? (
                      <Button size="sm" onClick={async () => {
                        if (!window.confirm(`Send your outcome for ${x.party.name} over the latest one in Vahikosha? The change made there is replaced (both stay in the visit's history).`)) return;
                        await addToOutbox(sendMineAnyway(x));
                        onChange();
                      }}>Send mine anyway</Button>
                    ) : null}
                    <Button size="sm" variant="ghost" onClick={async () => { await addToOutbox(cleared(x)); onChange(); }}>Try again</Button>
                    <Button size="sm" variant="ghost" onClick={() => void remove(x)}>Remove</Button>
                  </>
                ) : <Badge tone="info">Saved on phone</Badge>}
              </div>
            </li>
          ))}
        </ul>
      ) : <p className="muted">Nothing waiting.</p>}
      {data.sent?.length ? (
        <>
          <h3 className="card-title" style={{ marginTop: 12 }}>Sent lately</h3>
          <ul className="plain-list rank-list">
            {data.sent.slice(0, 10).map((x) => (
              <li key={x.id}>
                <div>
                  <div className="cell-main">{x.kind === "return" ? "Return request" : "Order"} {x.label ?? ""} · {x.party}</div>
                  <div className="cell-sub">Reached Vahikosha {fmt(x.at)}{x.status === "waiting_approval" ? " · waiting for approval" : ""}</div>
                </div>
                <Badge tone="success">Sent</Badge>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </Card>
  );
}

/** Open the locked offline copy with the password, while signed in or not. A wrong password
 *  changes nothing. */
export function PasswordUnlock({ login, label, onOpened }: { login: string; label: string; onOpened: () => void }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <form className="filters" onSubmit={async (e) => {
      e.preventDefault();
      setBusy(true);
      setError(null);
      const ok = await unlock(login, password, true).catch(() => false);
      setBusy(false);
      if (!ok) return setError("That password does not open the offline work on this phone.");
      setPassword("");
      onOpened();
    }}>
      <TextInput type="password" autoComplete="current-password" aria-label="Your password" placeholder="Your password" value={password} onChange={(e) => setPassword(e.target.value)} />
      <Button type="submit" variant="primary" size="sm" busy={busy}>{label}</Button>
      {error ? <span className="field-error" role="alert">{error}</span> : null}
    </form>
  );
}

/** Work written before a password change stays on the phone, locked with the old password. */
function LockedWork({ onChange }: { onChange: () => void }) {
  const [count, setCount] = useState(0);
  const [password, setPassword] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  useEffect(() => {
    void currentLogin().then((l) => lockedCount(l)).then(setCount).catch(() => setCount(0));
  }, []);
  if (!count) return null;
  return (
    <Banner tone="warning" title="Offline work from before your password changed">
      <form className="filters" onSubmit={async (e) => {
        e.preventDefault();
        const login = await currentLogin();
        const n = login ? await unlockOld(login, password).catch(() => null) : null;
        if (n == null) return setMsg("That password does not open it. Use the password you had when it was written.");
        setMsg(`${n} item${n === 1 ? "" : "s"} back in the outbox.`);
        setCount(await lockedCount(login));
        onChange();
      }}>
        <span>It is kept on this phone. Enter your old password to send it.</span>
        <TextInput type="password" aria-label="Old password" value={password} onChange={(e) => setPassword(e.target.value)} />
        <Button type="submit" size="sm">Open it</Button>
        {msg ? <span className="cell-sub">{msg}</span> : null}
      </form>
    </Banner>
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

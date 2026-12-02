import { FormEvent, useEffect, useId, useMemo, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Icon, Loading, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { SearchBox, Segmented, useDebounced } from "../../../ui/list";
import { dmy, percent, qty } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { FreshnessBadge, type Freshness } from "../Tally";
import { PartyPicker } from "../money/Entries";
import { inr, toPaise, todayIso, type PartyRef } from "../money/shared";
import { Photo } from "./photos";

// Prices kept by Vahikosha: lists with dated history, a party's own prices, Tally's prices brought
// in once, Excel in and out, the previous billed price and the price check screen.

export type GstMode = "with" | "before";
export type PriceEntry = {
  id: string; price_paise: number | null; gst_mode: GstMode; starts_on: string;
  before_gst_paise: number | null; with_gst_paise: number | null;
  reason: string | null; source: "manual" | "excel" | "tally"; set_at: number; set_by: string | null;
  from?: "party" | "party_list" | "group_list" | "default_list"; list?: { id: string; name: string } | null;
};
export type PriceList = {
  id: string; name: string; gst_mode: GstMode; is_default: boolean; note: string | null; archived: boolean; version: number;
  priced_products: number; parties: number; groups: number;
};
type TallyLevel = { level: string | null; name: string; items: number };
type ListsResp = { lists: PriceList[]; can_edit: boolean; tally: { brought_in_at: number | null; brought_in_by: string | null; levels: TallyLevel[] } };

export const gstLabel = (m: GstMode) => (m === "with" ? "with GST" : "before GST");
const SOURCE_LABEL: Record<PriceEntry["source"], string> = { manual: "Set here", excel: "Excel file", tally: "From Tally" };
export const FROM_LABEL: Record<NonNullable<PriceEntry["from"]>, string> = {
  party: "Their own price", party_list: "Their price list", group_list: "Their group's price list", default_list: "Default price list",
};

/** A price with the other side of GST under it, when it can be worked out. */
export function PriceText({ e, big }: { e: PriceEntry; big?: boolean }) {
  if (e.price_paise == null) return <span className="muted">Not on this list</span>;
  const other = e.gst_mode === "with" ? e.before_gst_paise : e.with_gst_paise;
  return (
    <span className="price-text">
      <span className={big ? "stat-value num" : "num cell-main"}>{inr(e.price_paise)}</span>
      <span className="cell-sub">{gstLabel(e.gst_mode)}{other != null ? ` · ${inr(other)} ${gstLabel(e.gst_mode === "with" ? "before" : "with")}` : ""}</span>
    </span>
  );
}

// ---------- the lists ----------

export function PriceLists() {
  const s = useSession();
  const r = useLoad<ListsResp>(s.ws("/price-lists"));
  const [open, setOpen] = useState<string | null>(null);
  const [making, setMaking] = useState(false);
  const [editing, setEditing] = useState<PriceList | null>(null);
  const [bringing, setBringing] = useState(false);
  if (open) return <ListPrices id={open} onBack={() => { setOpen(null); void r.reload(); }} />;
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  const live = d.lists.filter((l) => !l.archived);
  const archived = d.lists.filter((l) => l.archived);
  return (
    <div className="stack">
      <div className="toolbar">
        <p className="muted">Vahikosha keeps your selling prices. Every change is kept with who made it, when and why. Nothing here changes Tally.</p>
        {d.can_edit ? <Button variant="primary" icon="add" onClick={() => setMaking(true)}>New price list</Button> : null}
      </div>
      {d.tally.levels.length && d.can_edit ? (
        <Banner
          tone={d.tally.brought_in_at ? "info" : "warning"}
          title={d.tally.brought_in_at ? "Tally's prices were brought in" : "Bring in your prices from Tally"}
          action={<Button size="sm" icon="tally" onClick={() => setBringing(true)}>{d.tally.brought_in_at ? "Bring in again" : "Bring in prices"}</Button>}
        >
          {d.tally.brought_in_at
            ? `On ${formatDateTime(d.tally.brought_in_at)}${d.tally.brought_in_by ? ` by ${d.tally.brought_in_by}` : ""}. Prices are now kept here; changes made in Tally do not come across on their own.`
            : `Tally has ${d.tally.levels.map((l) => `${l.name} (${l.items} item${l.items === 1 ? "" : "s"})`).join(", ")}. Bring them in once to start your lists, then keep prices here.`}
        </Banner>
      ) : null}
      {live.length === 0 ? (
        <EmptyState icon="price-list" title="No price lists yet">
          <p>Make a list such as Retail, Wholesale or Dealer{d.tally.levels.length ? ", or bring in Tally's prices" : ""}. The first list is used for every party until you give them another.</p>
        </EmptyState>
      ) : (
        <ul className="list-cards">
          {live.map((l) => (
            <li key={l.id}>
              <Card>
                <div className="list-card">
                  <button type="button" className="link-btn list-card-main" onClick={() => setOpen(l.id)}>
                    <span className="cell-main"><Icon name="price-list" size={16} /> {l.name}</span>
                    <span className="cell-sub">Prices {gstLabel(l.gst_mode)} · {l.priced_products} product{l.priced_products === 1 ? "" : "s"} priced</span>
                    <span className="cell-sub">{l.is_default ? "Used for every party without its own list" : `${l.parties} part${l.parties === 1 ? "y" : "ies"}, ${l.groups} group${l.groups === 1 ? "" : "s"}`}</span>
                  </button>
                  <div className="list-card-side">
                    {l.is_default ? <Badge tone="info">Default</Badge> : null}
                    {d.can_edit ? <Button size="sm" variant="ghost" icon="edit" onClick={() => setEditing(l)} aria-label={`Change ${l.name}`} /> : null}
                    <Button size="sm" onClick={() => setOpen(l.id)}>Open</Button>
                  </div>
                </div>
              </Card>
            </li>
          ))}
        </ul>
      )}
      {archived.length ? <p className="cell-sub">Archived: {archived.map((l) => <button key={l.id} type="button" className="link-btn" onClick={() => setEditing(l)}>{l.name}</button>)}</p> : null}
      <ListDialog open={making || !!editing} list={editing} onClose={() => { setMaking(false); setEditing(null); }} onSaved={(l) => { setMaking(false); setEditing(null); void r.reload(); if (!editing) setOpen(l.id); }} />
      <BringInDialog open={bringing} levels={d.tally.levels} again={!!d.tally.brought_in_at} onClose={() => setBringing(false)} onDone={() => void r.reload()} />
    </div>
  );
}

function ListDialog({ open, list, onClose, onSaved }: { open: boolean; list: PriceList | null; onClose: () => void; onSaved: (l: PriceList) => void }) {
  const s = useSession();
  const formId = useId();
  const [name, setName] = useState("");
  const [mode, setMode] = useState<GstMode>("before");
  const [def, setDef] = useState(false);
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!open) return;
    setName(list?.name ?? "");
    setMode(list?.gst_mode ?? "before");
    setDef(list?.is_default ?? false);
    setNote(list?.note ?? "");
    setError(null);
  }, [open, list]);
  async function save(body: Record<string, unknown>) {
    setError(null);
    setBusy(true);
    try {
      const out = await bridge.api<PriceList>(list ? "PATCH" : "POST", list ? s.ws(`/price-lists/${list.id}`) : s.ws("/price-lists"), body);
      onSaved(out);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    void save(list ? { name, gst_mode: mode, is_default: def || undefined, note, version: list.version } : { name, gst_mode: mode, is_default: def, note });
  }
  return (
    <Dialog open={open} title={list ? `Change ${list.name}` : "New price list"} onClose={onClose}
      footer={
        <>
          {list && !list.is_default ? <Button variant="ghost" busy={busy} onClick={() => void save({ archived: !list.archived, version: list.version })}>{list.archived ? "Bring back" : "Archive"}</Button> : null}
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" type="submit" form={formId} busy={busy}>{list ? "Save" : "Make list"}</Button>
        </>
      }>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Name" required hint="For example Retail, Wholesale or Dealer">{(p) => <TextInput {...p} value={name} maxLength={60} onChange={(e) => setName(e.target.value)} autoFocus />}</Field>
        <fieldset className="radio-row">
          <legend className="field-label">Prices on this list are</legend>
          <label className="check"><input type="radio" name={`${formId}-gst`} checked={mode === "before"} disabled={!!list?.priced_products} onChange={() => setMode("before")} /> Before GST (GST added on the bill)</label>
          <label className="check"><input type="radio" name={`${formId}-gst`} checked={mode === "with"} disabled={!!list?.priced_products} onChange={() => setMode("with")} /> With GST (the price the customer pays)</label>
          {list?.priced_products ? <span className="cell-sub">This list has prices, so this cannot change. Make a new list instead.</span> : null}
        </fieldset>
        <label className="check"><input type="checkbox" checked={def} disabled={list?.is_default} onChange={(e) => setDef(e.target.checked)} /> Use for every party that has no list of its own</label>
        <Field label="Note">{(p) => <TextInput {...p} value={note} maxLength={300} onChange={(e) => setNote(e.target.value)} />}</Field>
      </form>
    </Dialog>
  );
}

type BringResult = { lists: { list: { id: string; name: string; made: boolean }; added: number; unchanged: number; left_out: string[] }[] };

function BringInDialog({ open, levels, again, onClose, onDone }: { open: boolean; levels: TallyLevel[]; again: boolean; onClose: () => void; onDone: () => void }) {
  const s = useSession();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<BringResult | null>(null);
  useEffect(() => {
    if (open) (setError(null), setResult(null));
  }, [open]);
  async function go() {
    setBusy(true);
    setError(null);
    try {
      setResult(await bridge.api<BringResult>("POST", s.ws("/prices/from-tally"), { confirm: true }));
      onDone();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={open} title="Bring in prices from Tally" onClose={onClose}
      footer={result ? <Button variant="primary" onClick={onClose}>Done</Button> : <><Button onClick={onClose}>Cancel</Button><Button variant="primary" icon="tally" busy={busy} onClick={() => void go()}>Bring in</Button></>}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {result ? (
        <div className="stack">
          {result.lists.map((l) => (
            <div key={l.list.id}>
              <p className="cell-main">{l.list.name}{l.list.made ? " (new list)" : ""}</p>
              <p className="cell-sub">{l.added} price{l.added === 1 ? "" : "s"} added, {l.unchanged} already the same.</p>
              {l.left_out.length ? <Banner tone="warning" title={`${l.left_out.length} left out`}>{l.left_out.slice(0, 5).join("; ")}{l.left_out.length > 5 ? "…" : ""}</Banner> : null}
            </div>
          ))}
        </div>
      ) : (
        <div className="stack">
          <p>Vahikosha reads Tally's prices in force today and puts each in a list of the same name, before GST:</p>
          <ul className="plain-list">{levels.map((l) => <li key={l.name}><span className="cell-main">{l.name}</span> <span className="cell-sub">· {l.items} item{l.items === 1 ? "" : "s"}</span></li>)}</ul>
          <p className="cell-sub">Where Tally has quantity slabs, the first slab's price is used (slabs come with sales orders in Phase 5). A price above a product's MRP is left out and listed. {again ? "Prices already the same are not added again." : "After this, keep prices in Vahikosha."} Nothing is written to Tally.</p>
        </div>
      )}
    </Dialog>
  );
}

// ---------- one list ----------

type ListRow = {
  product_id: string; name: string; unit: string | null; hsn: string | null; gst_rate_bp: number | null; mrp_paise: number | null; in_tally: boolean;
  current: PriceEntry | null; upcoming: PriceEntry | null; tally_price: { price_paise: number; unit: string | null; starts_on: string } | null;
};
type ListResp = { list: PriceList; today: string; products: ListRow[]; total: number };
type Change = { product_id: string; name: string; unit: string | null; old_paise: number | null; new_paise: number | null };
type PlanResp = { saved: boolean; starts_on: string; changes: Change[]; unchanged: number; problems: string[] };

function ListPrices({ id, onBack }: { id: string; onBack: () => void }) {
  const s = useSession();
  const [q, setQ] = useState("");
  const [show, setShow] = useState<"all" | "missing" | "priced" | "upcoming">("all");
  const dq = useDebounced(q);
  const r = useLoad<ListResp>(s.ws(`/price-lists/${id}/prices?limit=1000&q=${encodeURIComponent(dq)}${show === "all" ? "" : `&show=${show}`}`));
  const [edits, setEdits] = useState<Record<string, string>>({});
  const [startsOn, setStartsOn] = useState(todayIso());
  const [reason, setReason] = useState("");
  const [review, setReview] = useState<{ plan: PlanResp; send: () => Promise<PlanResp> } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const canEdit = s.can("prices", "edit");
  const canExport = s.can("prices", "export");
  const changed = Object.entries(edits).filter(([, v]) => v.trim() !== "");

  function items() {
    const out: { product_id: string; price_paise: number | null }[] = [];
    for (const [pid, v] of changed) {
      if (v.trim().toLowerCase() === "remove") out.push({ product_id: pid, price_paise: null });
      else {
        const p = toPaise(v);
        if (p == null || p <= 0) throw new Error(`"${v}" is not a price.`);
        out.push({ product_id: pid, price_paise: p });
      }
    }
    return out;
  }

  async function check() {
    setError(null);
    setNote(null);
    let body: Record<string, unknown>;
    try {
      body = { items: items(), starts_on: startsOn, reason };
    } catch (e) {
      return setError((e as Error).message);
    }
    setBusy(true);
    try {
      const plan = await bridge.api<PlanResp>("POST", s.ws(`/price-lists/${id}/prices`), { ...body, check_only: true });
      setReview({ plan, send: () => bridge.api<PlanResp>("POST", s.ws(`/price-lists/${id}/prices`), body) });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function importFile(f: File | undefined) {
    if (!f) return;
    setError(null);
    setNote(null);
    setBusy(true);
    try {
      const data = await fileBase64(f);
      const body = { data, starts_on: startsOn, reason: reason || `Excel file ${f.name}` };
      const plan = await bridge.api<PlanResp>("POST", s.ws(`/price-lists/${id}/import`), { ...body, check_only: true });
      setReview({ plan, send: () => bridge.api<PlanResp>("POST", s.ws(`/price-lists/${id}/import`), body) });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
      if (file.current) file.current.value = "";
    }
  }

  async function exportFile() {
    setError(null);
    try {
      const blob = await bridge.download(s.ws(`/price-lists/${id}/export`));
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = `vahikosha-prices-${(r.data?.list.name ?? "list").replace(/[^a-z0-9]+/gi, "-")}.xlsx`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
    } catch (e) {
      setError((e as Error).message);
    }
  }

  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  return (
    <div className="stack">
      <div><Button icon="back" variant="ghost" onClick={onBack}>All price lists</Button></div>
      <div className="toolbar">
        <div>
          <h2 className="section-title">{d.list.name} {d.list.is_default ? <Badge tone="info">Default</Badge> : null}</h2>
          <p className="cell-sub">Prices {gstLabel(d.list.gst_mode)}. {d.list.note ?? ""}</p>
        </div>
        <div className="filters">
          {canExport ? <Button icon="export" onClick={() => void exportFile()}>Excel</Button> : null}
          {canEdit ? <Button icon="upload" busy={busy} onClick={() => file.current?.click()}>Bring in Excel</Button> : null}
          <input ref={file} type="file" hidden accept=".xlsx,application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" onChange={(e) => void importFile(e.target.files?.[0])} />
        </div>
      </div>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {note ? <Banner tone="success">{note}</Banner> : null}
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Find a product" />
        <Segmented label="Show" value={show} onChange={setShow} options={[{ id: "all", label: "All" }, { id: "missing", label: "No price" }, { id: "priced", label: "Priced" }, { id: "upcoming", label: "Changes coming" }]} />
      </div>
      {d.products.length === 0 ? <EmptyState icon="price-list" title="No product here" /> : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Product</th><th className="num-col hide-sm">MRP</th><th className="num-col">Price now</th><th className="hide-sm">Next change</th><th className="num-col hide-sm">In Tally</th>
                {canEdit ? <th className="num-col">New price</th> : null}
              </tr>
            </thead>
            <tbody>
              {d.products.map((p) => (
                <tr key={p.product_id}>
                  <td><div className="cell-main">{p.name}</div><div className="cell-sub">{[p.unit, p.gst_rate_bp != null ? `GST ${percent(p.gst_rate_bp)}` : "GST rate not known", p.in_tally ? null : "not in Tally"].filter(Boolean).join(" · ")}</div></td>
                  <td className="num-col num hide-sm">{p.mrp_paise != null ? inr(p.mrp_paise) : "—"}</td>
                  <td className="num-col">{p.current?.price_paise != null ? <><div className="num cell-main">{inr(p.current.price_paise)}</div><div className="cell-sub">since {dmy(p.current.starts_on)}</div></> : <span className="muted">—</span>}</td>
                  <td className="hide-sm">{p.upcoming ? <span>{p.upcoming.price_paise != null ? inr(p.upcoming.price_paise) : "Off the list"} <span className="cell-sub">from {dmy(p.upcoming.starts_on)}</span></span> : <span className="muted">—</span>}</td>
                  <td className="num-col num hide-sm">{p.tally_price ? inr(p.tally_price.price_paise) : "—"}</td>
                  {canEdit ? (
                    <td className="num-col">
                      <label className="sr-only" htmlFor={`np-${p.product_id}`}>New price for {p.name}</label>
                      <input id={`np-${p.product_id}`} className="input input-price num" inputMode="decimal" placeholder="₹" value={edits[p.product_id] ?? ""}
                        onChange={(e) => setEdits((x) => ({ ...x, [p.product_id]: e.target.value }))} />
                    </td>
                  ) : null}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {canEdit ? (
        <div className="save-bar">
          <span className="cell-main">{changed.length ? `${changed.length} price${changed.length === 1 ? "" : "s"} to change` : "Type new prices in the last column. Write REMOVE to take a product off the list."}</span>
          <div className="filters">
            <label className="inline-field">From <input type="date" className="input" value={startsOn} onChange={(e) => setStartsOn(e.target.value)} /></label>
            <label className="sr-only" htmlFor="price-reason">Reason</label>
            <input id="price-reason" className="input" placeholder="Reason (for example Company price rise)" maxLength={300} value={reason} onChange={(e) => setReason(e.target.value)} />
            <Button variant="primary" disabled={!changed.length} busy={busy} onClick={() => void check()}>Check and save</Button>
          </div>
        </div>
      ) : null}
      <ReviewDialog
        review={review?.plan ?? null}
        onClose={() => setReview(null)}
        onConfirm={async () => {
          if (!review) return;
          const out = await review.send();
          setReview(null);
          setEdits({});
          setReason("");
          setNote(`${out.changes.length} price${out.changes.length === 1 ? "" : "s"} saved, from ${dmy(out.starts_on)}.`);
          void r.reload();
        }}
      />
    </div>
  );
}

export function fileBase64(f: File): Promise<string> {
  return new Promise((ok, fail) => {
    const rd = new FileReader();
    rd.onload = () => ok(String(rd.result).split(",")[1] ?? "");
    rd.onerror = () => fail(new Error("The file could not be read."));
    rd.readAsDataURL(f);
  });
}

/** A change of more than a quarter either way is shown, in case of a typing slip. */
const bigChange = (c: Change) => c.old_paise != null && c.new_paise != null && c.old_paise > 0 && Math.abs(c.new_paise - c.old_paise) * 4 > c.old_paise;

function ReviewDialog({ review, onClose, onConfirm }: { review: PlanResp | null; onClose: () => void; onConfirm: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => setError(null), [review]);
  if (!review) return null;
  const blocked = review.problems.length > 0;
  return (
    <Dialog open title="Check the price changes" size="lg" onClose={onClose}
      footer={<><Button onClick={onClose}>{blocked ? "Back" : "Cancel"}</Button>{!blocked && review.changes.length ? <Button variant="primary" busy={busy} onClick={async () => { setBusy(true); setError(null); try { await onConfirm(); } catch (e) { setError((e as Error).message); } finally { setBusy(false); } }}>Save {review.changes.length} change{review.changes.length === 1 ? "" : "s"}</Button> : null}</>}>
      <div className="stack">
        {error ? <Banner tone="danger">{error}</Banner> : null}
        {blocked ? (
          <Banner tone="danger" title="Fix these first. Nothing has been saved.">
            <ul className="plain-list">{review.problems.slice(0, 20).map((p, i) => <li key={i}>{p}</li>)}</ul>
            {review.problems.length > 20 ? <p>And {review.problems.length - 20} more.</p> : null}
          </Banner>
        ) : null}
        {review.changes.some(bigChange) ? <Banner tone="warning">Some prices change by more than a quarter. Check them for a typing slip before saving.</Banner> : null}
        <p className="cell-sub">From {dmy(review.starts_on)}. {review.unchanged ? `${review.unchanged} already the same, left as they are.` : ""} The old prices stay in the history.</p>
        {review.changes.length ? (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Product</th><th className="num-col">Now</th><th className="num-col">New</th></tr></thead>
              <tbody>
                {review.changes.map((c) => (
                  <tr key={c.product_id}>
                    <td className="cell-main">{c.name}</td>
                    <td className="num-col num">{c.old_paise != null ? inr(c.old_paise) : "—"}</td>
                    <td className="num-col num">
                      {c.new_paise != null ? inr(c.new_paise) : "Off the list"}
                      {bigChange(c) ? <div><Badge tone="warning">{c.new_paise! < c.old_paise! ? "Down" : "Up"} {Math.round(Math.abs(c.new_paise! - c.old_paise!) * 100 / c.old_paise!)}%</Badge></div> : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : <p className="muted">Nothing would change.</p>}
      </div>
    </Dialog>
  );
}

// ---------- one product's prices ----------

type ProductPricesResp = {
  product: { id: string; name: string; unit: string | null; gst_rate_bp: number | null; mrp_paise: number | null };
  lists: { list: { id: string; name: string; gst_mode: GstMode; is_default: boolean; archived: boolean }; current: PriceEntry | null; upcoming: PriceEntry | null; history: PriceEntry[] }[];
  party_prices: { party: { id: string; name: string }; current: PriceEntry | null; upcoming: PriceEntry | null }[];
  tally: { level: string | null; starts_on: string; from_qty: number; price_paise: number; unit: string | null; discount_bp: number | null }[];
  today: string; can_edit: boolean;
};

export function ProductPricesTab({ productId }: { productId: string }) {
  const s = useSession();
  const r = useLoad<ProductPricesResp>(s.ws(`/products/${productId}/prices`));
  const [history, setHistory] = useState<string | null>(null);
  const [changing, setChanging] = useState<{ id: string; name: string; gst_mode: GstMode } | null>(null);
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  const live = d.lists.filter((l) => !l.list.archived);
  return (
    <div className="stack">
      <Card title="Price lists">
        {live.length === 0 ? <p className="muted">No price lists yet. Make one under Inventory, Prices.</p> : (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>List</th><th className="num-col">Price now</th><th className="hide-sm">Next change</th><th>Set</th><th /></tr></thead>
              <tbody>
                {live.map((l) => (
                  <tr key={l.list.id}>
                    <td><div className="cell-main">{l.list.name}</div>{l.list.is_default ? <div className="cell-sub">Default</div> : null}</td>
                    <td className="num-col">{l.current ? <PriceText e={l.current} /> : <span className="muted">Not on this list</span>}</td>
                    <td className="hide-sm">{l.upcoming ? <span>{l.upcoming.price_paise != null ? inr(l.upcoming.price_paise) : "Off the list"} <span className="cell-sub">from {dmy(l.upcoming.starts_on)}</span></span> : <span className="muted">—</span>}</td>
                    <td>{l.current ? <span className="cell-sub">{dmy(l.current.starts_on)} · {SOURCE_LABEL[l.current.source]}{l.current.set_by ? ` · ${l.current.set_by}` : ""}</span> : null}</td>
                    <td className="row-actions">
                      {l.history.length ? <Button size="sm" variant="ghost" icon="history" onClick={() => setHistory(history === l.list.id ? null : l.list.id)}>History</Button> : null}
                      {d.can_edit ? <Button size="sm" variant="ghost" icon="edit" onClick={() => setChanging({ id: l.list.id, name: l.list.name, gst_mode: l.list.gst_mode })}>Change</Button> : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {history ? <History rows={d.lists.find((l) => l.list.id === history)?.history ?? []} /> : null}
        {d.product.mrp_paise != null ? <p className="cell-sub">MRP {inr(d.product.mrp_paise)} with GST. No price can go above it.</p> : <p className="cell-sub">No MRP set for this product.</p>}
      </Card>
      {d.party_prices.length ? (
        <Card title="Parties with their own price">
          <ul className="plain-list">
            {d.party_prices.map((pp) => (
              <li key={pp.party.id} className="kv-row">
                <button type="button" className="link-btn" onClick={() => s.openParty(pp.party.id)}>{pp.party.name}</button>
                {pp.current?.price_paise != null ? <PriceText e={pp.current} /> : <span className="muted">From {pp.upcoming ? dmy(pp.upcoming.starts_on) : "—"}</span>}
              </li>
            ))}
          </ul>
        </Card>
      ) : null}
      {d.tally.length ? (
        <Card title="Prices in Tally (for reference)">
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Tally price</th><th>From</th><th className="num-col">From quantity</th><th className="num-col">Rate</th></tr></thead>
              <tbody>
                {d.tally.map((t, i) => (
                  <tr key={i}><td>{t.level ?? "Standard selling price"}</td><td>{t.starts_on.startsWith("1900") ? "—" : dmy(t.starts_on)}</td><td className="num-col num">{t.from_qty ? qty(t.from_qty, t.unit) : "Any"}</td><td className="num-col num">{inr(t.price_paise)}{t.discount_bp ? <span className="cell-sub"> less {percent(t.discount_bp)}</span> : null}</td></tr>
                ))}
              </tbody>
            </table>
          </div>
          <p className="cell-sub">Before GST, as Tally keeps them. Vahikosha's lists are the ones used.</p>
        </Card>
      ) : null}
      <ChangePriceDialog list={changing} product={d.product} onClose={() => setChanging(null)} onSaved={() => { setChanging(null); void r.reload(); }} />
    </div>
  );
}

function History({ rows }: { rows: PriceEntry[] }) {
  return (
    <div className="table-wrap">
      <table className="table">
        <thead><tr><th>From</th><th className="num-col">Price</th><th>Why</th><th className="hide-sm">Who, when</th></tr></thead>
        <tbody>
          {rows.map((e) => (
            <tr key={e.id}>
              <td>{dmy(e.starts_on)}</td>
              <td className="num-col num">{e.price_paise != null ? inr(e.price_paise) : "Off the list"}</td>
              <td>{e.reason ?? <span className="muted">—</span>} <span className="cell-sub">· {SOURCE_LABEL[e.source]}</span></td>
              <td className="hide-sm cell-sub">{e.set_by ?? "—"} · {formatDateTime(e.set_at)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ChangePriceDialog({ list, product, onClose, onSaved }: {
  list: { id: string; name: string; gst_mode: GstMode } | null; product: { id: string; name: string; mrp_paise: number | null }; onClose: () => void; onSaved: () => void;
}) {
  const s = useSession();
  const formId = useId();
  const [price, setPrice] = useState("");
  const [from, setFrom] = useState(todayIso());
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (list) (setPrice(""), setFrom(todayIso()), setReason(""), setError(null));
  }, [list]);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!list) return;
    const remove = price.trim().toLowerCase() === "remove";
    const p = remove ? null : toPaise(price);
    if (!remove && (p == null || p <= 0)) return setError("Type the new price, for example 1250.50.");
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/price-lists/${list.id}/prices`), { items: [{ product_id: product.id, price_paise: p }], starts_on: from, reason });
      onSaved();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={!!list} title={list ? `${product.name} on ${list.name}` : ""} onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>Save price</Button></>}>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label={`New price (₹, ${list ? gstLabel(list.gst_mode) : ""})`} required hint={product.mrp_paise != null ? `MRP ${inr(product.mrp_paise)} with GST` : "Write REMOVE to take it off this list"}>
          {(p) => <TextInput {...p} inputMode="decimal" value={price} onChange={(e) => setPrice(e.target.value)} autoFocus />}
        </Field>
        <div className="form-row">
          <Field label="From">{(p) => <TextInput {...p} type="date" value={from} onChange={(e) => setFrom(e.target.value)} />}</Field>
          <Field label="Reason">{(p) => <TextInput {...p} value={reason} maxLength={300} onChange={(e) => setReason(e.target.value)} />}</Field>
        </div>
      </form>
    </Dialog>
  );
}

// ---------- previous billed price ----------

type BillLine = { voucher_guid: string; date: string; voucher_type: string; number: string | null; qty: number; unit: string | null; rate_paise: number | null; discount_bp: number | null; amount_paise: number };
export type Previous = {
  state: "ok" | "product_not_in_tally" | "party_not_in_tally" | "never_sold"; message: string | null; freshness: Freshness; gst_mode: GstMode;
  last?: BillLine; recent?: BillLine[]; range?: { low_paise: number; high_paise: number; bills: number; since: string }; stale_note?: string;
};

/** The last prices this product was billed at to this party in Tally. Built once; sales orders
 *  use it again in Phase 5. */
export function PreviousPricePanel({ p }: { p: Previous | null }) {
  if (!p) return <Card title="Previous billed price"><p className="muted">Pick a party to see what they were billed before.</p></Card>;
  return (
    <Card title="Previous billed price" actions={<FreshnessBadge f={p.freshness} />}>
      {p.state !== "ok" || !p.last ? <p className="muted">{p.message}</p> : (
        <div className="stack">
          <div className="prev-last">
            <span className="stat-value num">{p.last.rate_paise != null ? inr(p.last.rate_paise) : "—"}<span className="cell-sub"> / {p.last.unit ?? "unit"} before GST</span></span>
            <span className="cell-sub">
              {dmy(p.last.date)} · {p.last.voucher_type} {p.last.number ?? ""} · {qty(p.last.qty, p.last.unit)}{p.last.discount_bp ? ` · discount ${percent(p.last.discount_bp)}` : ""}
            </span>
          </div>
          {p.stale_note ? <Banner tone="warning">{p.stale_note}</Banner> : null}
          {p.recent && p.recent.length > 1 ? (
            <div className="table-wrap">
              <table className="table">
                <thead><tr><th>Date</th><th>Bill</th><th className="num-col">Quantity</th><th className="num-col">Rate</th></tr></thead>
                <tbody>{p.recent.map((l, i) => <tr key={`${l.voucher_guid}|${i}`}><td>{dmy(l.date)}</td><td>{l.number ?? l.voucher_type}</td><td className="num-col num">{qty(l.qty, l.unit)}</td><td className="num-col num">{l.rate_paise != null ? inr(l.rate_paise) : "—"}</td></tr>)}</tbody>
              </table>
            </div>
          ) : null}
          {p.range ? <p className="cell-sub">{p.range.bills} bill{p.range.bills === 1 ? "" : "s"} since {dmy(p.range.since)}: lowest {inr(p.range.low_paise)}, highest {inr(p.range.high_paise)}.</p> : null}
        </div>
      )}
    </Card>
  );
}

// ---------- price check ----------

type ProductHit = { id: string; name: string; unit: string | null; brand: string | null; image_id: string | null };

export function ProductPicker({ value, onChange }: { value: ProductHit | null; onChange: (p: ProductHit | null) => void }) {
  const s = useSession();
  const id = useId();
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<ProductHit[]>([]);
  const [active, setActive] = useState(0);
  const dq = useDebounced(q.trim(), 200);
  useEffect(() => {
    if (dq.length < 1) return setHits([]);
    let live = true;
    bridge.api<{ products: ProductHit[] }>("GET", s.ws(`/products?limit=8&q=${encodeURIComponent(dq)}`)).then((r) => live && (setHits(r.products), setActive(0)), () => undefined);
    return () => {
      live = false;
    };
  }, [dq, s]);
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
      <input id={id} className="input" role="combobox" aria-label="Product" aria-expanded={hits.length > 0} aria-controls={`${id}-list`} autoComplete="off"
        placeholder="Type a product name, other name or barcode" value={q} onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(hits.length - 1, a + 1)));
          else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
          else if (e.key === "Enter" && hits[active]) (e.preventDefault(), onChange(hits[active]));
        }} />
      {hits.length ? (
        <ul id={`${id}-list`} role="listbox" className="search-results">
          {hits.map((h, i) => (
            <li key={h.id} role="option" aria-selected={i === active} className="search-hit" onMouseDown={(e) => (e.preventDefault(), onChange(h))}>
              <span className="cell-main">{h.name}</span>
              {h.brand ? <span className="cell-sub">{h.brand}</span> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

type CheckResp = {
  product: { id: string; name: string; unit: string | null; mrp_paise: number | null; gst_rate_bp: number | null; image_id: string | null; brand: string | null; pack_size: string | null; stock: { qty: number | null; state: "ok" | "low" | "out" | "none" } };
  party: { id: string; name: string } | null; sees_prices: boolean;
  price?: PriceEntry | null; previous?: Previous | null; lists?: { id: string; name: string; gst_mode: GstMode; current: PriceEntry | null }[];
};

export function PriceCheck() {
  const s = useSession();
  const [party, setParty] = useState<PartyRef | null>(null);
  const [product, setProduct] = useState<ProductHit | null>(null);
  const path = product ? s.ws(`/price-check?product_id=${product.id}${party ? `&party_id=${party.id}` : ""}`) : null;
  const r = useLoad<CheckResp>(path);
  const d = path ? r.data : null;
  return (
    <div className="stack">
      <Card>
        <div className="form-row">
          {s.can("parties") ? <Field label="Party">{() => <PartyPicker value={party} onChange={setParty} />}</Field> : null}
          <Field label="Product">{() => <ProductPicker value={product} onChange={setProduct} />}</Field>
        </div>
      </Card>
      {!product ? <EmptyState icon="price-check" title="Pick a product">{s.can("parties") ? <p>Pick a party too, to see their price and what they were billed before.</p> : null}</EmptyState> : r.error ? <Banner tone="danger">{r.error}</Banner> : !d ? <Loading /> : (
        <>
          <div className="price-check">
            <Card>
              <div className="pc-product">
                <Photo id={d.product.image_id} thumb alt="" />
                <div className="stack">
                  <span className="cell-main">{d.product.name}</span>
                  <span className="cell-sub">{[d.product.brand, d.product.pack_size].filter(Boolean).join(" · ")}</span>
                  <span>{d.product.stock.qty != null ? <span className="num">{qty(d.product.stock.qty, d.product.unit)} in stock</span> : null} <StockState state={d.product.stock.state} /></span>
                  {d.product.mrp_paise != null ? <span className="cell-sub">MRP {inr(d.product.mrp_paise)}</span> : null}
                </div>
              </div>
            </Card>
            {d.sees_prices ? (
              <Card title={party ? `${party.name}'s price` : "Price"}>
                {d.price ? (
                  <div className="stack">
                    <PriceText e={d.price} big />
                    <span className="cell-sub">{d.price.from ? FROM_LABEL[d.price.from] : ""}{d.price.list ? `: ${d.price.list.name}` : ""} · since {dmy(d.price.starts_on)}</span>
                  </div>
                ) : <p className="muted">No price set{party ? " for this party" : ""}. Add it to a price list.</p>}
              </Card>
            ) : null}
          </div>
          {d.sees_prices ? <PreviousPricePanel p={party ? d.previous ?? null : null} /> : null}
          {d.sees_prices && d.lists?.length ? (
            <Card title="On each list">
              <ul className="plain-list">{d.lists.map((l) => <li key={l.id} className="kv-row"><span>{l.name}</span>{l.current ? <PriceText e={l.current} /> : <span className="muted">—</span>}</li>)}</ul>
            </Card>
          ) : null}
        </>
      )}
    </div>
  );
}

function StockState({ state }: { state: "ok" | "low" | "out" | "none" }) {
  if (state === "out") return <Badge tone="danger">Out of stock</Badge>;
  if (state === "low") return <Badge tone="warning">Low stock</Badge>;
  if (state === "none") return <Badge>Not in Tally</Badge>;
  return <Badge tone="success">In stock</Badge>;
}

// ---------- on the party page ----------

type PartyProductsResp = {
  linked: boolean; freshness: Freshness; fy_start: string; today: string; sees_prices: boolean;
  products: { item: string; product_id: string | null; product: string | null; unit: string | null; first_date: string; last_date: string; bills: number; days_since_last: number; usual_gap_days: number | null; stopped: boolean; qty_this_year: number; last_rate_paise?: number | null; amount_this_year_paise?: number }[];
};

/** What a party buys, from the Tally copy, with the products it seems to have stopped buying. */
export function PartyProductsTab({ partyId }: { partyId: string }) {
  const s = useSession();
  const r = useLoad<PartyProductsResp>(s.can("inventory") ? s.ws(`/parties/${partyId}/products`) : null);
  const [only, setOnly] = useState<"all" | "stopped">("all");
  const rows = useMemo(() => (r.data?.products ?? []).filter((p) => only === "all" || p.stopped), [r.data, only]);
  if (!s.can("inventory")) return null;
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  if (!d.linked) return <EmptyState icon="inventory" title="Not in Tally yet"><p>This party has no Tally ledger, so there are no Tally bills to read.</p></EmptyState>;
  const stopped = d.products.filter((p) => p.stopped).length;
  return (
    <div className="stack">
      <div className="toolbar">
        <Segmented label="Show" value={only} onChange={setOnly} options={[{ id: "all", label: `All (${d.products.length})` }, { id: "stopped", label: `Stopped buying (${stopped})` }]} />
        <FreshnessBadge f={d.freshness} />
      </div>
      {rows.length === 0 ? <EmptyState icon="inventory" title={only === "stopped" ? "Nothing they stopped buying" : "No sales in Tally yet"} /> : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr><th>Product</th><th>Last bought</th>{d.sees_prices ? <th className="num-col">Last rate</th> : null}<th className="num-col">This year</th><th className="num-col hide-sm">Bills</th></tr>
            </thead>
            <tbody>
              {rows.map((p) => (
                <tr key={p.item} className={p.product_id ? "row-link" : undefined} tabIndex={p.product_id ? 0 : undefined}
                  onClick={() => p.product_id && s.openProduct(p.product_id)} onKeyDown={(e) => e.key === "Enter" && p.product_id && s.openProduct(p.product_id)}>
                  <td><div className="cell-main">{p.product ?? p.item}</div>{p.stopped ? <Badge tone="warning">Stopped? {p.days_since_last} days, usually every {p.usual_gap_days}</Badge> : null}</td>
                  <td>{dmy(p.last_date)} <span className="cell-sub">· {p.days_since_last} days ago</span></td>
                  {d.sees_prices ? <td className="num-col num">{p.last_rate_paise != null ? inr(p.last_rate_paise) : "—"}</td> : null}
                  <td className="num-col num">{qty(p.qty_this_year, p.unit)}{d.sees_prices && p.amount_this_year_paise ? <div className="cell-sub">{inr(p.amount_this_year_paise)}</div> : null}</td>
                  <td className="num-col num hide-sm">{p.bills}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <p className="cell-sub">From Tally's sales bills. Rates are before GST. "This year" is from {dmy(d.fy_start)}.</p>
    </div>
  );
}

type PricingResp = {
  own_list_id: string | null; group_list_id: string | null; group: string | null;
  buys_on: { from: string; id: string; name: string } | null;
  own_prices: { product: { id: string; name: string; unit: string | null }; current: PriceEntry | null; upcoming: PriceEntry | null }[];
  can_edit: boolean;
};

/** Which list a party buys on, and its own prices. */
export function PartyPricingCard({ partyId }: { partyId: string }) {
  const s = useSession();
  const r = useLoad<PricingResp>(s.can("prices") ? s.ws(`/parties/${partyId}/pricing`) : null);
  const lists = useLoad<ListsResp>(s.can("prices") ? s.ws("/price-lists") : null);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  if (!s.can("prices")) return null;
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  async function setList(list_id: string) {
    setError(null);
    try {
      await bridge.api("PUT", s.ws(`/parties/${partyId}/price-list`), { list_id: list_id || null });
      void r.reload();
    } catch (e) {
      setError((e as Error).message);
    }
  }
  const from = d.buys_on ? ({ party_list: "its own list", group_list: `its group ${d.group ?? ""}`, default_list: "the default list" } as Record<string, string>)[d.buys_on.from] : null;
  return (
    <Card title="Prices" actions={d.can_edit ? <Button size="sm" icon="add" onClick={() => setAdding(true)}>Own price</Button> : null}>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      <dl className="kv">
        <dt>Buys on</dt>
        <dd>{d.buys_on ? `${d.buys_on.name} (${from})` : "No price list yet"}</dd>
      </dl>
      {d.can_edit ? (
        <Field label="Price list for this party">
          {(p) => (
            <Select {...p} value={d.own_list_id ?? ""} onChange={(e) => void setList(e.target.value)}>
              <option value="">{d.group_list_id ? "Same as its group" : "The default list"}</option>
              {lists.data?.lists.filter((l) => !l.archived).map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
            </Select>
          )}
        </Field>
      ) : null}
      {d.own_prices.length ? (
        <ul className="plain-list">
          {d.own_prices.map((o) => (
            <li key={o.product.id} className="kv-row">
              <button type="button" className="link-btn" onClick={() => s.openProduct(o.product.id)}>{o.product.name}</button>
              {o.current?.price_paise != null ? <PriceText e={o.current} /> : <span className="cell-sub">{o.upcoming ? `From ${dmy(o.upcoming.starts_on)}` : "Ended"}</span>}
            </li>
          ))}
        </ul>
      ) : <p className="cell-sub">No prices of its own. A party's own price wins over any list.</p>}
      <OwnPriceDialog open={adding} partyId={partyId} onClose={() => setAdding(false)} onSaved={() => { setAdding(false); void r.reload(); }} />
    </Card>
  );
}

function OwnPriceDialog({ open, partyId, onClose, onSaved }: { open: boolean; partyId: string; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const formId = useId();
  const [product, setProduct] = useState<ProductHit | null>(null);
  const [price, setPrice] = useState("");
  const [mode, setMode] = useState<GstMode>("before");
  const [from, setFrom] = useState(todayIso());
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open) (setProduct(null), setPrice(""), setFrom(todayIso()), setReason(""), setError(null));
  }, [open]);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!product) return setError("Pick the product.");
    const end = price.trim().toLowerCase() === "end";
    const p = end ? null : toPaise(price);
    if (!end && (p == null || p <= 0)) return setError("Type the price, for example 1250.50.");
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/parties/${partyId}/prices`), { product_id: product.id, price_paise: p, gst_mode: mode, starts_on: from, reason });
      onSaved();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={open} title="Party's own price" onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>Save price</Button></>}>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Product" required>{() => <ProductPicker value={product} onChange={setProduct} />}</Field>
        <div className="form-row">
          <Field label="Price (₹)" required hint="Write END to stop this party's own price">{(p) => <TextInput {...p} inputMode="decimal" value={price} onChange={(e) => setPrice(e.target.value)} />}</Field>
          <Field label="GST">{(p) => <Select {...p} value={mode} onChange={(e) => setMode(e.target.value as GstMode)}><option value="before">Before GST</option><option value="with">With GST</option></Select>}</Field>
        </div>
        <div className="form-row">
          <Field label="From">{(p) => <TextInput {...p} type="date" value={from} onChange={(e) => setFrom(e.target.value)} />}</Field>
          <Field label="Reason">{(p) => <TextInput {...p} value={reason} maxLength={300} onChange={(e) => setReason(e.target.value)} />}</Field>
        </div>
      </form>
    </Dialog>
  );
}

import { FormEvent, useEffect, useId, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, CopyButton, Dialog, EmptyState, Field, Loading, Select, TextInput, formatDateTime } from "../../../ui/kit";
import { SearchBox, useDebounced } from "../../../ui/list";
import { dmy } from "../../../ui/money";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { PartyPicker } from "../money/Entries";
import type { PartyRef } from "../money/shared";
import { Photo } from "./photos";
import type { PriceList } from "./prices";

// Shared catalogues: a chosen set of products as a link anyone can open, or as a PDF, with prices
// shown or hidden. A link can be switched off at any time. Public pages never show cost or
// quantities.

type PriceMode = "none" | "list" | "party";
export type Share = {
  id: string; title: string; note: string | null; token: string; price_mode: PriceMode;
  list: { id: string; name: string | null } | null; party: { id: string; name: string | null } | null;
  show_stock: boolean; link_on: boolean; expires_on: string | null; views: number; last_viewed_at: number | null;
  created_at: number; created_by: string | null; products: number; product_ids: string[];
};

export const shareUrl = (token: string) => `${location.origin}/catalogue/${token}`;

function priceWords(s: Share) {
  if (s.price_mode === "list") return `Prices from ${s.list?.name ?? "a price list"}`;
  if (s.price_mode === "party") return `${s.party?.name ?? "A party"}'s prices`;
  return "No prices shown";
}

async function saveBlob(blob: Blob, name: string) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
}

export function Shares() {
  const s = useSession();
  const r = useLoad<{ shares: Share[]; today: string }>(s.ws("/catalogue-shares"));
  const [editing, setEditing] = useState<Share | "new" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const canShare = s.can("inventory", "export");

  async function toggle(sh: Share) {
    setError(null);
    setBusy(sh.id);
    try {
      await bridge.api("PATCH", s.ws(`/catalogue-shares/${sh.id}`), { link_on: !sh.link_on });
      await r.reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }
  async function pdf(sh: Share) {
    setError(null);
    setBusy(`pdf-${sh.id}`);
    try {
      await saveBlob(await bridge.download(s.ws(`/catalogue-shares/${sh.id}/pdf`)), `${sh.title.replace(/[^a-z0-9]+/gi, "-")}.pdf`);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const today = r.data.today;
  return (
    <div className="stack">
      <div className="toolbar">
        <p className="muted">Pick products and send them as a link or a PDF. The person opening it sees photos, names, packs and the prices you choose. They never see your cost or stock quantities.</p>
        {canShare ? <Button variant="primary" icon="share" onClick={() => setEditing("new")}>Share products</Button> : null}
      </div>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {r.data.shares.length === 0 ? (
        <EmptyState icon="share" title="Nothing shared yet"><p>Make a catalogue for a customer, with or without prices, and send the link on WhatsApp.</p></EmptyState>
      ) : (
        <ul className="list-cards">
          {r.data.shares.map((sh) => {
            const expired = !!sh.expires_on && sh.expires_on < today;
            const live = sh.link_on && !expired;
            const url = shareUrl(sh.token);
            return (
              <li key={sh.id}>
                <Card>
                  <div className="share-card">
                    <div className="stack-sm">
                      <span className="cell-main">{sh.title} {live ? <Badge tone="success">Link on</Badge> : <Badge tone="danger">{expired ? "Link ended" : "Link off"}</Badge>}</span>
                      <span className="cell-sub">{sh.products} product{sh.products === 1 ? "" : "s"} · {priceWords(sh)}{sh.show_stock ? " · shows in stock or not" : ""}</span>
                      <span className="cell-sub">
                        Made {formatDateTime(sh.created_at)}{sh.created_by ? ` by ${sh.created_by}` : ""} · opened {sh.views} time{sh.views === 1 ? "" : "s"}{sh.last_viewed_at ? `, last ${formatDateTime(sh.last_viewed_at)}` : ""}
                        {sh.expires_on ? ` · ${expired ? "ended" : "ends"} ${dmy(sh.expires_on)}` : ""}
                      </span>
                      {live ? <code className="share-url">{url}</code> : null}
                    </div>
                    <div className="share-actions">
                      {live ? (
                        <>
                          <CopyButton text={url} label="Copy link" />
                          <a className="btn btn-secondary btn-sm" href={`https://wa.me/?text=${encodeURIComponent(`${sh.title}\n${url}`)}`} target="_blank" rel="noopener noreferrer">WhatsApp</a>
                        </>
                      ) : null}
                      <Button size="sm" icon="export" busy={busy === `pdf-${sh.id}`} onClick={() => void pdf(sh)}>PDF</Button>
                      <Button size="sm" variant="ghost" icon="edit" onClick={() => setEditing(sh)}>Change</Button>
                      <Button size="sm" variant={sh.link_on ? "ghost" : "secondary"} icon={sh.link_on ? "link-off" : "link"} busy={busy === sh.id} onClick={() => void toggle(sh)}>
                        {sh.link_on ? "Switch link off" : "Switch link on"}
                      </Button>
                    </div>
                  </div>
                </Card>
              </li>
            );
          })}
        </ul>
      )}
      <ShareDialog share={editing} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); void r.reload(); }} />
    </div>
  );
}

type Pick = { id: string; name: string; brand: string | null; pack_size: string | null; image_id: string | null; hidden?: boolean };

function ShareDialog({ share, onClose, onSaved }: { share: Share | "new" | null; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const formId = useId();
  const editing = share && share !== "new" ? share : null;
  const [title, setTitle] = useState("");
  const [note, setNote] = useState("");
  const [mode, setMode] = useState<PriceMode>("none");
  const [listId, setListId] = useState("");
  const [party, setParty] = useState<PartyRef | null>(null);
  const [stock, setStock] = useState(false);
  const [expires, setExpires] = useState("");
  const [chosen, setChosen] = useState<Map<string, Pick>>(new Map());
  const [q, setQ] = useState("");
  const dq = useDebounced(q);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const canList = s.can("prices", "export");
  const canParty = s.can("prices") && s.can("parties");
  const lists = useLoad<{ lists: PriceList[] }>(share && canList ? s.ws("/price-lists") : null);
  const found = useLoad<{ products: Pick[] }>(share ? s.ws(`/products?limit=100&q=${encodeURIComponent(dq)}`) : null);

  useEffect(() => {
    if (!share) return;
    setError(null);
    setQ("");
    setTitle(editing?.title ?? "");
    setNote(editing?.note ?? "");
    setMode(editing?.price_mode ?? "none");
    setListId(editing?.list?.id ?? "");
    setParty(editing?.party ? { id: editing.party.id, name: editing.party.name ?? "" } : null);
    setStock(editing?.show_stock ?? false);
    setExpires(editing?.expires_on ?? "");
    const m = new Map<string, Pick>();
    for (const id of editing?.product_ids ?? []) m.set(id, { id, name: "", brand: null, pack_size: null, image_id: null });
    setChosen(m);
  }, [share]);

  // Fill in names for products already in a catalogue being changed.
  useEffect(() => {
    const missing = [...chosen.values()].filter((p) => !p.name).map((p) => p.id);
    if (!missing.length) return;
    let live = true;
    Promise.all(missing.slice(0, 200).map((id) => bridge.api<Pick>("GET", s.ws(`/products/${id}`)).catch(() => null))).then((rows) => {
      if (!live) return;
      setChosen((cur) => {
        const m = new Map(cur);
        for (const p of rows) if (p && m.has(p.id)) m.set(p.id, p);
        return m;
      });
    });
    return () => {
      live = false;
    };
  }, [chosen, s]);

  function flip(p: Pick) {
    setChosen((cur) => {
      const m = new Map(cur);
      if (m.has(p.id)) m.delete(p.id);
      else m.set(p.id, p);
      return m;
    });
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!chosen.size) return setError("Pick at least one product.");
    if (mode === "list" && !listId) return setError("Pick the price list to show.");
    if (mode === "party" && !party) return setError("Pick the party whose prices to show.");
    setBusy(true);
    setError(null);
    const body = {
      title, note, product_ids: [...chosen.keys()], price_mode: mode,
      list_id: mode === "list" ? listId : null, party_id: mode === "party" ? party?.id : null,
      show_stock: stock, expires_on: expires,
    };
    try {
      if (editing) await bridge.api("PATCH", s.ws(`/catalogue-shares/${editing.id}`), body);
      else await bridge.api("POST", s.ws("/catalogue-shares"), body);
      onSaved();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  const picked = [...chosen.values()];
  return (
    <Dialog open={!!share} size="lg" title={editing ? `Change ${editing.title}` : "Share products"} onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>{editing ? "Save" : `Make link (${chosen.size})`}</Button></>}>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <div className="form-row">
          <Field label="Title" hint="Shown at the top, for example Summer paints">{(p) => <TextInput {...p} value={title} maxLength={80} onChange={(e) => setTitle(e.target.value)} />}</Field>
          <Field label="Link ends on" hint="Leave empty to keep it on until you switch it off">{(p) => <TextInput {...p} type="date" value={expires} onChange={(e) => setExpires(e.target.value)} />}</Field>
        </div>
        <Field label="Note for the customer">{(p) => <TextInput {...p} value={note} maxLength={300} onChange={(e) => setNote(e.target.value)} />}</Field>
        <fieldset className="radio-row">
          <legend className="field-label">Prices</legend>
          <label className="check"><input type="radio" name={`${formId}-pm`} checked={mode === "none"} onChange={() => setMode("none")} /> Hide prices</label>
          {canList ? <label className="check"><input type="radio" name={`${formId}-pm`} checked={mode === "list"} onChange={() => setMode("list")} /> Show a price list</label> : null}
          {canParty ? <label className="check"><input type="radio" name={`${formId}-pm`} checked={mode === "party"} onChange={() => setMode("party")} /> Show one party's prices</label> : null}
        </fieldset>
        {mode === "list" ? (
          <Field label="Price list">
            {(p) => (
              <Select {...p} value={listId} onChange={(e) => setListId(e.target.value)}>
                <option value="">Pick a list</option>
                {lists.data?.lists.filter((l) => !l.archived).map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
              </Select>
            )}
          </Field>
        ) : null}
        {mode === "party" ? <Field label="Party" hint="Their own price where they have one, else their list">{() => <PartyPicker value={party} onChange={setParty} />}</Field> : null}
        <label className="check"><input type="checkbox" checked={stock} onChange={(e) => setStock(e.target.checked)} /> Say whether each product is in stock (never the quantity)</label>
        <div className="share-pick">
          <div className="stack-sm">
            <span className="field-label">Products ({chosen.size} picked)</span>
            <SearchBox value={q} onChange={setQ} placeholder="Find products to add" />
            <ul className="pick-list" aria-label="Products to pick">
              {found.data?.products.filter((p) => !p.hidden).map((p) => (
                <li key={p.id}>
                  <label className="pick-row">
                    <input type="checkbox" checked={chosen.has(p.id)} onChange={() => flip(p)} />
                    <Photo id={p.image_id} thumb alt="" className="pick-thumb" />
                    <span><span className="cell-main">{p.name}</span>{p.brand || p.pack_size ? <span className="cell-sub"> · {[p.brand, p.pack_size].filter(Boolean).join(" · ")}</span> : null}</span>
                  </label>
                </li>
              ))}
            </ul>
            {found.data && found.data.products.length ? (
              <Button size="sm" variant="ghost" onClick={() => setChosen((cur) => { const m = new Map(cur); for (const p of found.data!.products) if (!p.hidden) m.set(p.id, p); return m; })}>Pick all shown</Button>
            ) : null}
          </div>
          {picked.length ? (
            <div className="stack-sm">
              <span className="field-label">Picked</span>
              <ul className="chips">
                {picked.map((p) => (
                  <li key={p.id}><button type="button" className="chip" onClick={() => flip(p)} aria-label={`Take out ${p.name || "product"}`}>{p.name || "…"} ×</button></li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      </form>
    </Dialog>
  );
}

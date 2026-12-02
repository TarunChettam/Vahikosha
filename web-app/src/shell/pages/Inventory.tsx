import { FormEvent, useEffect, useId, useRef, useState } from "react";
import { bridge } from "../../bridge";
import { Badge, Banner, Button, Card, Dialog, EmptyState, Field, Icon, Loading, PageHeader, Select, Tabs, TextInput, formatDateTime } from "../../ui/kit";
import { Pager, SearchBox, useDebounced } from "../../ui/list";
import { dmy, percent, qty, rupees } from "../../ui/money";
import { useSession } from "../session";
import { useLoad } from "../useLoad";
import { FreshnessBadge, type Freshness } from "./Tally";
import { inr, toPaise } from "./money/shared";
import { makePhoto, Photo } from "./products/photos";
import { PriceCheck, PriceLists, ProductPricesTab } from "./products/prices";
import { Shares } from "./products/shares";

// Inventory and stock: one product catalogue, made from the Tally stock items, with photos and
// the details Tally does not hold; stock by godown and batch with expiry, as Tally works it out.

export type StockState = "ok" | "low" | "out" | "none";
export type Product = {
  id: string; name: string; source: "tally" | "vahikosha";
  tally: { linked: boolean; found: boolean; item: string | null; group: string | null; deleted_in_tally: boolean; synced_at: number | null };
  unit: string | null; hsn: string | null; gst_rate_bp: number | null; description: string | null; brand: string | null;
  category: { id: string; name: string } | null; pack_size: string | null; mrp_paise: number | null; barcode: string | null;
  other_names: string[]; min_stock_qty: number | null; hidden: boolean;
  stock: { qty: number | null; state: StockState; value_paise?: number | null; avg_cost_paise?: number | null };
  image_id: string | null; images: number; version: number;
};
type GodownRow = { godown: string; qty: number; value_paise?: number };
type BatchRow = { godown: string; batch: string | null; qty: number; expiry: string | null; made_on: string | null; days_left: number | null; value_paise?: number };
type ProductDetail = Product & {
  godowns: GodownRow[]; batches: BatchRow[];
  godown_check: { read: boolean; adds_up: boolean; godown_total: number; error: string | null; read_at: number | null } | null;
  photos: { id: string; mime: string; size_bytes: number; created_at: number }[];
  freshness: Freshness; today: string; sees_cost: boolean;
};
type Summary = { products: number; low: number; out: number; not_in_tally: number; near_expiry: number; expired: number; near_expiry_days: number; stock_value_paise?: number };
type ProductLists = { categories: { id: string; name: string; products: number }[]; brands: string[]; groups: string[]; godowns: string[]; units: string[] };

export function StockBadge({ state }: { state: StockState }) {
  if (state === "out") return <Badge tone="danger">Out of stock</Badge>;
  if (state === "low") return <Badge tone="warning">Low stock</Badge>;
  if (state === "none") return <Badge>Not in Tally</Badge>;
  return <Badge tone="success">In stock</Badge>;
}

export function Inventory() {
  const s = useSession();
  if (s.productId) return <ProductPage id={s.productId} onBack={() => s.openProduct(null)} />;
  return <Catalogue />;
}

type Tab = "products" | "alerts" | "prices" | "check" | "share";
const TABS: Tab[] = ["products", "alerts", "prices", "check", "share"];

function Catalogue() {
  const s = useSession();
  const [tab, setTab] = useState<Tab>(TABS.includes(s.tab as Tab) ? (s.tab as Tab) : "products");
  const [creating, setCreating] = useState(false);
  return (
    <div className="page">
      <PageHeader
        title="Inventory & Stock"
        subtitle="Your products with photos and stock from Tally. Stock items in Tally appear here on their own after each sync."
        actions={s.can("inventory", "create") ? <Button variant="primary" icon="add" onClick={() => setCreating(true)}>New product</Button> : null}
      />
      <Tabs
        tabs={[
          { id: "products", label: "Products", icon: "inventory" },
          { id: "alerts", label: "Stock alerts", icon: "low-stock" },
          ...(s.can("prices") ? [{ id: "prices" as Tab, label: "Prices", icon: "price-list" as const }] : []),
          { id: "check", label: "Price check", icon: "price-check" },
          ...(s.can("inventory", "export") ? [{ id: "share" as Tab, label: "Share", icon: "share" as const }] : []),
        ]}
        value={tab} onChange={setTab} label="Inventory"
      />
      {tab === "products" ? <ProductList /> : null}
      {tab === "alerts" ? <Alerts /> : null}
      {tab === "prices" ? <PriceLists /> : null}
      {tab === "check" ? <PriceCheck /> : null}
      {tab === "share" ? <Shares /> : null}
      <ProductDialog open={creating} onClose={() => setCreating(false)} onSaved={(p) => { setCreating(false); s.openProduct(p.id); }} />
    </div>
  );
}

const LIMIT = 48;

function ProductList() {
  const s = useSession();
  const [q, setQ] = useState("");
  const [category, setCategory] = useState("");
  const [group, setGroup] = useState("");
  const [brand, setBrand] = useState("");
  const [stock, setStock] = useState("");
  const [hidden, setHidden] = useState(false);
  const [offset, setOffset] = useState(0);
  const dq = useDebounced(q);
  useEffect(() => setOffset(0), [dq, category, group, brand, stock, hidden]);
  const lists = useLoad<ProductLists>(s.ws("/product-lists"));
  const qs = new URLSearchParams({ q: dq, category_id: category, group, brand, stock, limit: String(LIMIT), offset: String(offset) });
  if (hidden) qs.set("hidden", "true");
  const list = useLoad<{ products: Product[]; total: number; summary: Summary; freshness: Freshness; sees_cost: boolean }>(s.ws(`/products?${qs}`));
  const sum = list.data?.summary;
  const filtered = !!(dq || category || group || brand || stock || hidden);

  return (
    <>
      {sum ? (
        <div className="grid-cards">
          <Card><button type="button" className="stat stat-btn" onClick={() => setStock("")}><span className="stat-head"><Icon name="inventory" size={16} /> Products</span><span className="stat-value">{sum.products}</span>{sum.not_in_tally ? <span className="cell-sub">{sum.not_in_tally} not in Tally</span> : <span className="cell-sub">All linked to Tally</span>}</button></Card>
          <Card><button type="button" className="stat stat-btn" onClick={() => setStock("low")}><span className="stat-head"><Icon name="low-stock" size={16} /> Low or out of stock</span><span className="stat-value">{sum.low + sum.out}</span><span className="cell-sub">Below the minimum you set</span></button></Card>
          <Card><div className="stat"><span className="stat-head"><Icon name="expiry" size={16} /> Near expiry</span><span className="stat-value">{sum.near_expiry}</span><span className="cell-sub">{sum.expired ? `${sum.expired} batch${sum.expired > 1 ? "es" : ""} already expired` : `Within ${sum.near_expiry_days} days`}</span></div></Card>
          {sum.stock_value_paise != null ? <Card><div className="stat"><span className="stat-head"><Icon name="wallet" size={16} /> Stock value</span><span className="stat-value num">{inr(sum.stock_value_paise)}</span><span className="cell-sub">Tally's closing value</span></div></Card> : null}
        </div>
      ) : null}
      <div className="toolbar">
        <SearchBox value={q} onChange={setQ} placeholder="Search name, other name, barcode, HSN or brand" />
        <div className="filters">
          <label className="sr-only" htmlFor="f-stock">Stock</label>
          <Select id="f-stock" value={stock} onChange={(e) => setStock(e.target.value)}>
            <option value="">Any stock</option>
            <option value="in">In stock</option>
            <option value="low">Low stock</option>
            <option value="out">Out of stock</option>
            <option value="not_in_tally">Not in Tally</option>
          </Select>
          {lists.data?.groups.length ? (
            <>
              <label className="sr-only" htmlFor="f-group">Stock group</label>
              <Select id="f-group" value={group} onChange={(e) => setGroup(e.target.value)}>
                <option value="">All stock groups</option>
                {lists.data.groups.map((g) => <option key={g} value={g}>{g}</option>)}
              </Select>
            </>
          ) : null}
          {lists.data?.categories.length ? (
            <>
              <label className="sr-only" htmlFor="f-cat">Category</label>
              <Select id="f-cat" value={category} onChange={(e) => setCategory(e.target.value)}>
                <option value="">All categories</option>
                {lists.data.categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </Select>
            </>
          ) : null}
          {lists.data?.brands.length ? (
            <>
              <label className="sr-only" htmlFor="f-brand">Brand</label>
              <Select id="f-brand" value={brand} onChange={(e) => setBrand(e.target.value)}>
                <option value="">All brands</option>
                {lists.data.brands.map((b) => <option key={b} value={b}>{b}</option>)}
              </Select>
            </>
          ) : null}
          <label className="check"><input type="checkbox" checked={hidden} onChange={(e) => setHidden(e.target.checked)} /> Hidden</label>
          {list.data ? <FreshnessBadge f={list.data.freshness} /> : null}
        </div>
      </div>
      {list.error ? <Banner tone="danger">{list.error}</Banner> : !list.data ? <Loading /> : list.data.products.length === 0 ? (
        <EmptyState icon="inventory" title={filtered ? "No product matches" : "No products yet"}>
          {!filtered ? <p>Connect Tally to bring in your stock items, or add a product yourself.</p> : null}
        </EmptyState>
      ) : (
        <>
          <ul className="product-grid">
            {list.data.products.map((p) => (
              <li key={p.id}>
                <button type="button" className="product-card" onClick={() => s.openProduct(p.id)}>
                  <Photo id={p.image_id} thumb alt="" />
                  <span className="product-card-body">
                    <span className="cell-main">{p.name}</span>
                    <span className="cell-sub">{[p.brand, p.pack_size, p.tally.group].filter(Boolean).join(" · ") || " "}</span>
                    <span className="product-card-foot">
                      {p.stock.qty != null ? <span className="num">{qty(p.stock.qty, p.unit)}</span> : <span />}
                      <StockBadge state={p.stock.state} />
                    </span>
                  </span>
                </button>
              </li>
            ))}
          </ul>
          <Pager offset={offset} limit={LIMIT} total={list.data.total} onChange={setOffset} />
        </>
      )}
    </>
  );
}

type AlertResp = {
  low: Product[];
  expiry: { item: string; godown: string; batch: string | null; qty: number; expiry: string; days_left: number; product_id: string | null; unit: string | null; value_paise?: number }[];
  days: number; today: string; freshness: Freshness;
  godown_status: { read_at: number | null; error: string | null };
};

function Alerts() {
  const s = useSession();
  const [days, setDays] = useState("60");
  const r = useLoad<AlertResp>(s.ws(`/stock/alerts?days=${days}`));
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  const d = r.data;
  return (
    <div className="stack">
      <div className="toolbar">
        <FreshnessBadge f={d.freshness} />
        {d.godown_status.error ? <Badge tone="warning">Godown stock not read: see a product's Stock tab</Badge> : null}
      </div>
      <Card title="Low and out of stock" actions={<span className="cell-sub">Only products with a minimum level</span>}>
        {d.low.length === 0 ? <p className="muted">Nothing is below its minimum level. Set a minimum on a product's page to be told here.</p> : (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Product</th><th className="num-col">In stock</th><th className="num-col">Minimum</th><th>State</th></tr></thead>
              <tbody>
                {d.low.map((p) => (
                  <tr key={p.id} className="row-link" tabIndex={0} onClick={() => s.openProduct(p.id)} onKeyDown={(e) => e.key === "Enter" && s.openProduct(p.id)}>
                    <td><div className="cell-main">{p.name}</div><div className="cell-sub">{p.tally.group ?? ""}</div></td>
                    <td className="num-col num">{qty(p.stock.qty ?? 0, p.unit)}</td>
                    <td className="num-col num">{p.min_stock_qty != null ? qty(p.min_stock_qty, p.unit) : "—"}</td>
                    <td><StockBadge state={p.stock.state} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>
      <Card
        title="Expiry"
        actions={
          <>
            <label className="sr-only" htmlFor="f-days">Expiring within</label>
            <Select id="f-days" value={days} onChange={(e) => setDays(e.target.value)}>
              <option value="30">Within 30 days</option>
              <option value="60">Within 60 days</option>
              <option value="90">Within 90 days</option>
              <option value="180">Within 180 days</option>
            </Select>
          </>
        }
      >
        {d.expiry.length === 0 ? <p className="muted">No batch in stock expires within {d.days} days.</p> : (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Product</th><th>Batch</th><th className="hide-sm">Godown</th><th className="num-col">Quantity</th><th>Expires</th></tr></thead>
              <tbody>
                {d.expiry.map((x, i) => (
                  <tr key={`${x.item}|${x.godown}|${x.batch}|${i}`} className={x.product_id ? "row-link" : undefined} tabIndex={x.product_id ? 0 : undefined}
                    onClick={() => x.product_id && s.openProduct(x.product_id)} onKeyDown={(e) => e.key === "Enter" && x.product_id && s.openProduct(x.product_id)}>
                    <td className="cell-main">{x.item}</td>
                    <td className="mono">{x.batch ?? "—"}</td>
                    <td className="hide-sm">{x.godown}</td>
                    <td className="num-col num">{qty(x.qty, x.unit)}</td>
                    <td><ExpiryBadge date={x.expiry} days={x.days_left} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>
    </div>
  );
}

function ExpiryBadge({ date, days }: { date: string | null; days: number | null }) {
  if (!date) return <span className="muted">—</span>;
  if (days != null && days < 0) return <Badge tone="danger">Expired {dmy(date)}</Badge>;
  if (days != null && days <= 30) return <Badge tone="warning">{dmy(date)} · {days} day{days === 1 ? "" : "s"}</Badge>;
  return <span>{dmy(date)}{days != null ? <span className="cell-sub"> · {days} days</span> : null}</span>;
}

// ---------- one product ----------

type PTab = "summary" | "stock" | "movements" | "prices";

function ProductPage({ id, onBack }: { id: string; onBack: () => void }) {
  const s = useSession();
  const p = useLoad<ProductDetail>(s.ws(`/products/${id}`));
  const [tab, setTab] = useState<PTab>("summary");
  const [editing, setEditing] = useState(false);
  if (p.error) {
    return (
      <div className="page">
        <div><Button icon="back" variant="ghost" onClick={onBack}>All products</Button></div>
        <Banner tone="danger" title="Could not open this product">{p.error}</Banner>
      </div>
    );
  }
  if (!p.data) return <Loading label="Opening product" />;
  const d = p.data;
  return (
    <div className="page">
      <div><Button icon="back" variant="ghost" onClick={onBack}>All products</Button></div>
      <PageHeader
        title={d.name}
        subtitle={[d.tally.linked ? `Tally: ${d.tally.group ?? "stock item"}` : "Not in Tally", d.unit].filter(Boolean).join(" · ")}
        actions={s.can("inventory", "edit") ? <Button icon="edit" onClick={() => setEditing(true)}>Edit</Button> : null}
      />
      {d.hidden ? <Banner tone="warning">This product is hidden from the catalogue. Its history stays.</Banner> : null}
      {!d.tally.linked ? <Banner tone="info" title="Not in Tally">This product exists only in Vahikosha. It cannot go into anything pushed to Tally until Tally has a stock item of exactly this name; it links on its own at the next sync.</Banner> : null}
      {d.tally.linked && (!d.tally.found || d.tally.deleted_in_tally) ? <Banner tone="warning">This product's stock item is no longer in Tally (it may have been deleted). Vahikosha keeps it for history.</Banner> : null}
      <div className="grid-cards">
        <Card><div className="stat"><span className="stat-head"><Icon name="inventory" size={16} /> In stock</span><span className="stat-value num">{d.stock.qty != null ? qty(d.stock.qty, d.unit) : "—"}</span><StockBadge state={d.stock.state} /></div></Card>
        {d.stock.value_paise != null ? <Card><div className="stat"><span className="stat-head"><Icon name="wallet" size={16} /> Stock value</span><span className="stat-value num">{inr(d.stock.value_paise)}</span>{d.stock.avg_cost_paise != null ? <span className="cell-sub">Average cost {inr(d.stock.avg_cost_paise)} per {d.unit ?? "unit"}</span> : null}</div></Card> : null}
        {d.mrp_paise != null ? <Card><div className="stat"><span className="stat-head"><Icon name="price-list" size={16} /> MRP</span><span className="stat-value num">{inr(d.mrp_paise)}</span><span className="cell-sub">With GST, per {d.unit ?? "unit"}</span></div></Card> : null}
        <Card><div className="stat"><span className="stat-head"><Icon name="tally" size={16} /> Tally copy</span><FreshnessBadge f={d.freshness} /></div></Card>
      </div>
      <Tabs tabs={[{ id: "summary", label: "Summary" }, ...(d.tally.linked ? [{ id: "stock" as PTab, label: "Stock by godown" }, { id: "movements" as PTab, label: "Movements" }] : []), ...(s.can("prices") ? [{ id: "prices" as PTab, label: "Prices" }] : [])]} value={tab} onChange={setTab} label="Product" />
      {tab === "summary" ? <ProductSummary d={d} reload={() => void p.reload()} /> : null}
      {tab === "stock" ? <StockTab d={d} /> : null}
      {tab === "movements" ? <Movements id={id} unit={d.unit} /> : null}
      {tab === "prices" ? <ProductPricesTab productId={id} /> : null}
      <ProductDialog open={editing} product={d} onClose={() => setEditing(false)} onSaved={() => { setEditing(false); void p.reload(); }} />
    </div>
  );
}

function ProductSummary({ d, reload }: { d: ProductDetail; reload: () => void }) {
  return (
    <div className="two-col">
      <Photos d={d} reload={reload} />
      <Card title="Details">
        <dl className="kv">
          <dt>Unit</dt><dd>{d.unit ?? "—"}</dd>
          <dt>HSN</dt><dd className="mono">{d.hsn ?? "—"}</dd>
          <dt>GST</dt><dd>{percent(d.gst_rate_bp)}</dd>
          <dt>Stock group</dt><dd>{d.tally.group ?? "—"}</dd>
          <dt>Category</dt><dd>{d.category?.name ?? "—"}</dd>
          <dt>Brand</dt><dd>{d.brand ?? "—"}</dd>
          <dt>Pack size</dt><dd>{d.pack_size ?? "—"}</dd>
          <dt>MRP</dt><dd className="num">{d.mrp_paise != null ? inr(d.mrp_paise) : "—"}</dd>
          <dt>Barcode</dt><dd className="mono">{d.barcode ?? "—"}</dd>
          <dt>Other names</dt><dd>{d.other_names.length ? d.other_names.join(", ") : "—"}</dd>
          <dt>Minimum stock</dt><dd>{d.min_stock_qty != null ? qty(d.min_stock_qty, d.unit) : "Not set"}</dd>
        </dl>
        {d.description ? <p className="pre-wrap">{d.description}</p> : null}
        {d.tally.linked ? <p className="cell-sub">Name, unit, HSN and GST come from Tally.</p> : null}
      </Card>
    </div>
  );
}

function Photos({ d, reload }: { d: ProductDetail; reload: () => void }) {
  const s = useSession();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [big, setBig] = useState<string | null>(null);
  const can = s.can("inventory", "edit");
  async function add(files: FileList | null) {
    if (!files?.length) return;
    setError(null);
    setBusy(true);
    try {
      for (const f of Array.from(files).slice(0, 8)) {
        const photo = await makePhoto(f);
        await bridge.api("POST", s.ws(`/products/${d.id}/photos`), photo);
      }
      reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
      if (input.current) input.current.value = "";
    }
  }
  async function act(iid: string, action: "first" | "remove") {
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/products/${d.id}/photos/${iid}/${action}`), {});
      reload();
    } catch (e) {
      setError((e as Error).message);
    }
  }
  return (
    <Card title="Photos" actions={can && d.photos.length < 8 ? <Button size="sm" icon="camera" busy={busy} onClick={() => input.current?.click()}>Add photos</Button> : null}>
      <input ref={input} type="file" accept="image/jpeg,image/png,image/webp" multiple hidden onChange={(e) => void add(e.target.files)} />
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {d.photos.length === 0 ? (
        <div className="photo-empty"><Icon name="photo" size={32} /><span className="muted">No photos yet.{can ? " Add one from your phone's camera or the PC." : ""}</span></div>
      ) : (
        <ul className="photo-strip">
          {d.photos.map((ph, i) => (
            <li key={ph.id}>
              <button type="button" className="photo-btn" onClick={() => setBig(ph.id)} aria-label={`Open photo ${i + 1}`}>
                <Photo id={ph.id} thumb alt={`${d.name}, photo ${i + 1}`} />
              </button>
              {i === 0 ? <span className="cell-sub">Main photo</span> : can ? <Button size="sm" variant="ghost" onClick={() => void act(ph.id, "first")}>Make main</Button> : null}
              {can ? <Button size="sm" variant="ghost" icon="delete" onClick={() => void act(ph.id, "remove")} aria-label={`Remove photo ${i + 1}`} /> : null}
            </li>
          ))}
        </ul>
      )}
      <Dialog open={!!big} title={d.name} size="lg" onClose={() => setBig(null)}>
        {big ? <Photo id={big} alt={d.name} className="photo-big" /> : null}
      </Dialog>
    </Card>
  );
}

function StockTab({ d }: { d: ProductDetail }) {
  const c = d.godown_check;
  const cost = d.sees_cost;
  return (
    <div className="stack">
      {c?.error ? (
        <Banner tone="warning" title="Godown stock could not be read from Tally">
          Tally said: {c.error}. The figures below are from {c.read_at ? formatDateTime(c.read_at) : "no earlier read"}. The total stock is still current.
        </Banner>
      ) : null}
      {c && c.read && !c.adds_up ? (
        <Banner tone="warning" title="Godown figures do not add up">
          The godowns add up to {qty(c.godown_total, d.unit)}, but Tally's total is {qty(d.stock.qty ?? 0, d.unit)}. Trust the total until the next full sync.
        </Banner>
      ) : null}
      {c && !c.read && !c.error ? <Banner tone="info">Godown stock arrives with the next sync after the Tally connector is updated.</Banner> : null}
      <Card title="By godown">
        {d.godowns.length === 0 ? <p className="muted">No stock in any godown.</p> : (
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Godown</th><th className="num-col">Quantity</th>{cost ? <th className="num-col">Value</th> : null}</tr></thead>
              <tbody>
                {d.godowns.map((g) => (
                  <tr key={g.godown}><td><Icon name="godown" size={16} /> {g.godown}</td><td className="num-col num">{qty(g.qty, d.unit)}</td>{cost ? <td className="num-col num">{g.value_paise != null ? rupees(g.value_paise) : "—"}</td> : null}</tr>
                ))}
              </tbody>
              <tfoot><tr><th>Total in Tally</th><th className="num-col num">{qty(d.stock.qty ?? 0, d.unit)}</th>{cost ? <th className="num-col num">{d.stock.value_paise != null ? rupees(d.stock.value_paise) : "—"}</th> : null}</tr></tfoot>
            </table>
          </div>
        )}
      </Card>
      {d.batches.length ? (
        <Card title="Batches and expiry">
          <div className="table-wrap">
            <table className="table">
              <thead><tr><th>Batch</th><th>Godown</th><th className="num-col">Quantity</th><th className="hide-sm">Made on</th><th>Expires</th></tr></thead>
              <tbody>
                {d.batches.map((b, i) => (
                  <tr key={`${b.godown}|${b.batch}|${i}`}>
                    <td className="mono">{b.batch ?? "—"}</td><td>{b.godown}</td><td className="num-col num">{qty(b.qty, d.unit)}</td>
                    <td className="hide-sm">{dmy(b.made_on)}</td><td><ExpiryBadge date={b.expiry} days={b.days_left} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Card>
      ) : null}
    </div>
  );
}

type Movement = { guid: string; date: string; voucher_type: string; number: string | null; party: string | null; party_id: string | null; qty: number; unit: string | null; godown: string | null; rate_paise?: number | null; amount_paise?: number };

function Movements({ id, unit }: { id: string; unit: string | null }) {
  const s = useSession();
  const r = useLoad<{ movements: Movement[]; sees_prices: boolean }>(s.ws(`/products/${id}/movements`));
  if (r.error) return <Banner tone="danger">{r.error}</Banner>;
  if (!r.data) return <Loading />;
  if (!r.data.movements.length) return <EmptyState icon="inventory" title="No movements in Tally yet" />;
  const prices = r.data.sees_prices;
  return (
    <Card title="Latest 50 in Tally">
      <div className="table-wrap">
        <table className="table">
          <thead><tr><th>Date</th><th>Voucher</th><th>Party</th><th className="num-col">Quantity</th>{prices ? <><th className="num-col hide-sm">Rate</th><th className="num-col">Amount</th></> : null}</tr></thead>
          <tbody>
            {r.data.movements.map((m, i) => (
              <tr key={`${m.guid}|${i}`}>
                <td>{dmy(m.date)}</td>
                <td><div className="cell-main">{m.voucher_type}</div><div className="cell-sub">{m.number ?? ""}{m.godown ? ` · ${m.godown}` : ""}</div></td>
                <td>{m.party_id ? <button type="button" className="link-btn" onClick={() => s.openParty(m.party_id)}>{m.party}</button> : m.party ?? <span className="muted">—</span>}</td>
                <td className="num-col num">{qty(m.qty, m.unit || unit)}</td>
                {prices ? <><td className="num-col num hide-sm">{m.rate_paise != null ? rupees(m.rate_paise) : "—"}</td><td className="num-col num">{m.amount_paise != null ? rupees(Math.abs(m.amount_paise)) : "—"}</td></> : null}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

// ---------- new and edit ----------

function qtyText(t: number | null | undefined) {
  return t == null ? "" : String(t / 1000);
}
/** "12.5" -> 12500 thousandths; null for blank or not a number. */
export function toThousandths(s: string): number | null {
  const t = s.trim();
  if (!/^\d+(\.\d{1,3})?$/.test(t)) return null;
  const [w, f = ""] = t.split(".");
  return Number(w) * 1000 + Number(f.padEnd(3, "0"));
}

function init(p?: Product) {
  return {
    name: p?.name ?? "", unit: p?.unit ?? "Nos", hsn: p?.hsn ?? "", gst: p?.gst_rate_bp != null ? String(p.gst_rate_bp / 100) : "",
    description: p?.description ?? "", brand: p?.brand ?? "", category_id: p?.category?.id ?? "", pack_size: p?.pack_size ?? "",
    mrp: p?.mrp_paise != null ? rupees(p.mrp_paise).replace(/,/g, "") : "", barcode: p?.barcode ?? "", other_names: (p?.other_names ?? []).join(", "),
    min: qtyText(p?.min_stock_qty), hidden: p?.hidden ?? false,
  };
}

function ProductDialog({ open, product, onClose, onSaved }: { open: boolean; product?: Product; onClose: () => void; onSaved: (p: Product) => void }) {
  const s = useSession();
  const formId = useId();
  const lists = useLoad<ProductLists>(open ? s.ws("/product-lists") : null);
  const linked = product?.tally.linked ?? false;
  const [f, setF] = useState(() => init(product));
  const [newCat, setNewCat] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open) {
      setF(init(product));
      setError(null);
      setNewCat("");
    }
  }, [open, product]);
  const set = (k: keyof ReturnType<typeof init>) => (e: { target: { value: string } }) => setF((x) => ({ ...x, [k]: e.target.value }));

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    const mrp = f.mrp.trim() ? toPaise(f.mrp) : null;
    if (f.mrp.trim() && mrp == null) return setError("MRP is not a valid amount.");
    const min = f.min.trim() ? toThousandths(f.min) : null;
    if (f.min.trim() && min == null) return setError("Minimum stock must be a number (up to 3 decimals).");
    const gst = f.gst.trim() ? Math.round(Number(f.gst) * 100) : null;
    if (f.gst.trim() && (gst == null || Number.isNaN(gst))) return setError("GST rate must be a number, for example 18.");
    setBusy(true);
    try {
      let category_id: string | null = f.category_id || null;
      if (newCat.trim()) {
        const c = await bridge.api<{ id: string }>("POST", s.ws("/product-categories"), { name: newCat.trim() });
        category_id = c.id;
      }
      const body: Record<string, unknown> = {
        description: f.description, brand: f.brand, category_id, pack_size: f.pack_size, mrp_paise: mrp, barcode: f.barcode,
        other_names: f.other_names.split(",").map((x) => x.trim()).filter(Boolean), min_stock_qty: min,
      };
      if (!linked) Object.assign(body, { name: f.name, unit: f.unit, hsn: f.hsn, gst_rate_bp: gst });
      if (product) Object.assign(body, { version: product.version, hidden: f.hidden });
      const out = await bridge.api<Product>(product ? "PATCH" : "POST", product ? s.ws(`/products/${product.id}`) : s.ws("/products"), body);
      onSaved(out);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open={open} size="lg" title={product ? `Edit ${product.name}` : "New product"} onClose={onClose}
      footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form={formId} busy={busy}>{product ? "Save" : "Add product"}</Button></>}>
      <form id={formId} className="form" onSubmit={submit}>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        {linked ? <Banner tone="info">Name, unit, HSN and GST rate come from Tally. Change them in Tally.</Banner> : null}
        {!product ? <Banner tone="info">Products in Tally appear on their own. Add a product here only if it is not in Tally yet: it is marked "not in Tally" until Tally has a stock item of the same name.</Banner> : null}
        {!linked ? (
          <>
            <Field label="Product name" required>{(p) => <TextInput {...p} value={f.name} maxLength={200} onChange={set("name")} autoFocus />}</Field>
            <div className="form-row">
              <Field label="Unit" required>{(p) => (
                <>
                  <TextInput {...p} value={f.unit} maxLength={30} onChange={set("unit")} list={`${formId}-units`} />
                  <datalist id={`${formId}-units`}>{lists.data?.units.map((u) => <option key={u} value={u} />)}</datalist>
                </>
              )}</Field>
              <Field label="HSN">{(p) => <TextInput {...p} className="input mono" inputMode="numeric" value={f.hsn} maxLength={8} onChange={set("hsn")} />}</Field>
              <Field label="GST rate (%)">{(p) => <TextInput {...p} inputMode="decimal" value={f.gst} maxLength={5} onChange={set("gst")} />}</Field>
            </div>
          </>
        ) : null}
        <div className="form-row">
          <Field label="Brand">{(p) => (
            <>
              <TextInput {...p} value={f.brand} maxLength={100} onChange={set("brand")} list={`${formId}-brands`} />
              <datalist id={`${formId}-brands`}>{lists.data?.brands.map((b) => <option key={b} value={b} />)}</datalist>
            </>
          )}</Field>
          <Field label="Category">{(p) => (
            <Select {...p} value={newCat ? "__new" : f.category_id} onChange={(e) => (e.target.value === "__new" ? setNewCat(" ") : (setNewCat(""), setF((x) => ({ ...x, category_id: e.target.value }))))}>
              <option value="">None</option>
              {lists.data?.categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              {s.can("inventory", "edit") ? <option value="__new">New category…</option> : null}
            </Select>
          )}</Field>
          {newCat ? <Field label="New category name">{(p) => <TextInput {...p} value={newCat.trimStart()} maxLength={100} onChange={(e) => setNewCat(e.target.value || " ")} autoFocus />}</Field> : null}
        </div>
        <div className="form-row">
          <Field label="Pack size" hint="For example Box of 100">{(p) => <TextInput {...p} value={f.pack_size} maxLength={60} onChange={set("pack_size")} />}</Field>
          <Field label="MRP (₹, with GST)">{(p) => <TextInput {...p} inputMode="decimal" value={f.mrp} onChange={set("mrp")} />}</Field>
          <Field label="Barcode">{(p) => <TextInput {...p} className="input mono" value={f.barcode} maxLength={48} onChange={set("barcode")} />}</Field>
        </div>
        <div className="form-row">
          <Field label="Other names" hint="Names people search by, separated by commas (local or Kannada names)">{(p) => <TextInput {...p} value={f.other_names} onChange={set("other_names")} />}</Field>
          <Field label={`Minimum stock${product?.unit ? ` (${product.unit})` : ""}`} hint="Below this it shows as low stock">{(p) => <TextInput {...p} inputMode="decimal" value={f.min} onChange={set("min")} />}</Field>
        </div>
        <Field label="Description">{(p) => <textarea {...p} className="input textarea" rows={3} value={f.description} maxLength={2000} onChange={set("description")} />}</Field>
        {product ? <label className="check"><input type="checkbox" checked={f.hidden} onChange={(e) => setF((x) => ({ ...x, hidden: e.target.checked }))} /> Hide from the catalogue (kept for history)</label> : null}
      </form>
    </Dialog>
  );
}

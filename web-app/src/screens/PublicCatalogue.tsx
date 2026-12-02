import { useEffect, useMemo, useState } from "react";
import { rupees } from "../ui/money";
import { Banner, Icon, Loading } from "../ui/kit";

// The catalogue a business shares as a link. Anyone with the link can open it, with no sign-in.
// It shows only what the business chose: photos, names, packs, MRP and maybe a price, never cost
// or quantities.

type Item = {
  id: string; name: string; unit: string | null; brand: string | null; pack_size: string | null; description: string | null;
  category: string | null; mrp_paise: number | null; photo: string | null;
  price?: { price_paise: number; gst_mode: "with" | "before"; before_gst_paise: number | null; with_gst_paise: number | null };
  stock?: "in_stock" | "low" | "out" | "ask";
};
type View = {
  business: { name: string; gstin: string | null }; title: string; note: string | null; today: string;
  price_label: string | null; show_stock: boolean; pdf: string; products: Item[];
};

const inr = (p: number) => `₹${rupees(p)}`;
const STOCK: Record<NonNullable<Item["stock"]>, { word: string; tone: string }> = {
  in_stock: { word: "In stock", tone: "success" }, low: { word: "Few left", tone: "warning" }, out: { word: "Out of stock", tone: "danger" }, ask: { word: "Ask us", tone: "neutral" },
};
function dmy(iso: string) {
  const [y, m, d] = iso.split("-");
  return d && m && y ? `${d}-${m}-${y}` : iso;
}

export function PublicCatalogue({ token }: { token: string }) {
  const [view, setView] = useState<View | null>(null);
  const [error, setError] = useState<{ title: string; text: string } | null>(null);
  const [q, setQ] = useState("");
  const [big, setBig] = useState<Item | null>(null);

  useEffect(() => {
    fetch(`/api/v1/public/catalogue/${encodeURIComponent(token)}`, { credentials: "omit", cache: "no-store" })
      .then(async (r) => {
        if (r.ok) return setView((await r.json()) as View);
        if (r.status === 403) setError({ title: "This link is switched off", text: "The business has switched this catalogue off. Ask them for a new link." });
        else if (r.status === 404) setError({ title: "Catalogue not found", text: "Check that the whole link was copied." });
        else setError({ title: "The catalogue could not open", text: "Try again in a moment." });
      })
      .catch(() => setError({ title: "No connection", text: "Check your internet and try again." }));
  }, [token]);

  useEffect(() => {
    if (view) document.title = `${view.title} · ${view.business.name}`;
  }, [view]);

  const groups = useMemo(() => {
    if (!view) return [];
    const needle = q.trim().toLowerCase();
    const shown = view.products.filter((p) => !needle || [p.name, p.brand, p.category, p.pack_size].some((x) => x?.toLowerCase().includes(needle)));
    const by = new Map<string, Item[]>();
    for (const p of shown) {
      const k = p.category ?? "";
      by.set(k, [...(by.get(k) ?? []), p]);
    }
    // Named groups first, then anything without one.
    return [...by.entries()].sort(([a], [b]) => (a === "") === (b === "") ? a.localeCompare(b) : a === "" ? 1 : -1);
  }, [view, q]);

  if (error) {
    return (
      <main className="pub">
        <div className="pub-wrap" style={{ paddingTop: 64 }}>
          <Banner tone="warning" title={error.title}>{error.text}</Banner>
        </div>
      </main>
    );
  }
  if (!view) return <Loading label="Opening the catalogue" />;
  return (
    <main className="pub">
      <header className="pub-head">
        <div className="pub-wrap">
          <p className="pub-business">{view.business.name}{view.business.gstin ? <span className="pub-gstin"> · GSTIN {view.business.gstin}</span> : null}</p>
          <h1 className="pub-title">{view.title}</h1>
          {view.note ? <p className="pub-note">{view.note}</p> : null}
          <p className="pub-meta">
            {view.products.length} product{view.products.length === 1 ? "" : "s"}
            {view.price_label ? ` · ${view.price_label.replace(/\.$/, "")}` : ""} · as on {dmy(view.today)}
          </p>
          <div className="pub-tools">
            <div className="search">
              <Icon name="search" size={16} />
              <input className="input" aria-label="Find a product" placeholder="Find a product" value={q} onChange={(e) => setQ(e.target.value)} />
            </div>
            <a className="btn btn-secondary" href={view.pdf} download>
              <Icon name="export" size={16} /> PDF
            </a>
          </div>
        </div>
      </header>
      <div className="pub-wrap">
        {groups.length === 0 ? <p className="muted" style={{ padding: "32px 0" }}>No product matches.</p> : null}
        {groups.map(([cat, items]) => (
          <section key={cat} className="pub-section">
            {groups.length > 1 ? <h2 className="pub-cat">{cat || "Other products"}</h2> : null}
            <ul className="pub-grid">
              {items.map((p) => (
                <li key={p.id} className="pub-card">
                  <button type="button" className="pub-photo" onClick={() => p.photo && setBig(p)} aria-label={p.photo ? `Bigger photo of ${p.name}` : undefined} disabled={!p.photo}>
                    {p.photo ? <img src={p.photo} alt="" loading="lazy" /> : <Icon name="inventory" size={32} />}
                  </button>
                  <div className="pub-body">
                    <span className="pub-name">{p.name}</span>
                    {p.brand || p.pack_size ? <span className="pub-sub">{[p.brand, p.pack_size].filter(Boolean).join(" · ")}</span> : null}
                    {p.price ? (
                      <span className="pub-price">
                        <span className="num">{inr(p.price.price_paise)}</span>
                        <span className="pub-sub">{p.price.gst_mode === "with" ? "with GST" : "+ GST"}{p.unit ? ` / ${p.unit}` : ""}</span>
                      </span>
                    ) : null}
                    {p.mrp_paise != null ? <span className="pub-sub">MRP {inr(p.mrp_paise)}</span> : null}
                    {p.stock ? <span className={`pub-stock pub-stock-${STOCK[p.stock].tone}`}>{STOCK[p.stock].word}</span> : null}
                  </div>
                </li>
              ))}
            </ul>
          </section>
        ))}
        <footer className="pub-foot">Prices and stock can change. Please confirm when you order. Made with Vahikosha.</footer>
      </div>
      {big?.photo ? (
        <div className="pub-zoom" role="dialog" aria-modal="true" aria-label={big.name} onClick={() => setBig(null)} onKeyDown={(e) => e.key === "Escape" && setBig(null)}>
          <img src={`${big.photo}?size=large`} alt={big.name} />
          <button type="button" className="btn btn-secondary" autoFocus onClick={() => setBig(null)}>Close</button>
        </div>
      ) : null}
    </main>
  );
}

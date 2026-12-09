// Small pieces the sales screens share: status chips, free stock with its freshness, the list of
// documents (table on a PC, cards on a phone) and the companies this person may sell in.

import { useEffect, useId, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Icon } from "../../../ui/kit";
import { useDebounced } from "../../../ui/list";
import { dmy, qty, rupees } from "../../../ui/money";
import type { Perm } from "../../session";
import { useSession } from "../../session";
import type { Freshness } from "../Tally";
import { DispatchProgressBadge } from "../dispatch/shared";
import { KIND, PROGRESS, STATUS, reasonText, replacedLabel } from "./logic";
import type { DocSummary, FreeStock as FreeStockT, Progress } from "./types";

export function StatusBadge({ status, expired, replaced }: { status: DocSummary["status"]; expired?: boolean; replaced?: string | null }) {
  if (replaced) return <Badge tone="neutral">{replaced}</Badge>;
  if (expired) return <Badge tone="warning">Expired</Badge>;
  const [label, tone] = STATUS[status] ?? [status, "neutral"];
  return <Badge tone={tone}>{label}</Badge>;
}

/** Invoice progress, only once an order is confirmed (a draft has nothing to invoice yet). */
export function ProgressBadge({ p, status }: { p: Progress | null; status: DocSummary["status"] }) {
  if (!p || (status !== "confirmed" && status !== "closed")) return null;
  const [label, tone] = PROGRESS[p];
  return <Badge tone={tone}>{label}</Badge>;
}

const FRESH: Record<Freshness["state"], [string, "success" | "info" | "warning" | "neutral"]> = {
  live: ["Live", "success"], cached: ["Cached", "info"], stale: ["Stale", "warning"], never: ["Not synced", "neutral"],
};

/** "12 Nos free" with whether the Tally copy is live, cached or stale. Short stock never blocks. */
export function FreeStock({ f, unit, want }: { f: FreeStockT | null | undefined; unit?: string | null; want?: number | null }) {
  if (!f) return <span className="muted">—</span>;
  const [label, tone] = FRESH[f.freshness.state];
  const when = f.freshness.last_success_at ? new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(f.freshness.last_success_at) : "never";
  const short = want != null && f.free_qty != null && want > Math.max(0, f.free_qty);
  return (
    <span className="free-stock">
      <span className="num">{f.free_qty == null ? "Not in Tally" : f.free_qty < 0 ? `${qty(-f.free_qty, unit)} short` : `${qty(f.free_qty, unit)} free`}</span>
      <span title={`Tally copy: ${label}, last synced ${when}`}><Badge tone={tone}>{label}</Badge></span>
      {short ? <Badge tone="warning">Short: will stay pending</Badge> : null}
    </span>
  );
}

/** Rupees, or a dash when this person may not see prices. */
export function Money({ paise }: { paise: number | null | undefined }) {
  return paise == null ? <span className="muted" title="Prices are not shown for your role">—</span> : <span className="num">{rupees(paise)}</span>;
}

/** The documents of a list: a dense table on a PC, cards on a phone. */
export function DocRows({ docs, onOpen, showReasons }: { docs: DocSummary[]; onOpen: (id: string) => void; showReasons?: boolean }) {
  const labels = new Map(docs.map((d) => [d.id, d.label]));
  const replaced = (d: DocSummary) => replacedLabel(d.replaced_by, d.replaced_by ? labels.get(d.replaced_by) : null);
  return (
    <>
      <div className="table-wrap sales-table">
        <table className="table">
          <thead>
            <tr>
              <th>Number</th><th>Date</th><th>Party</th><th>Companies</th><th className="num-col">Total with GST</th><th>Status</th>
            </tr>
          </thead>
          <tbody>
            {docs.map((d) => (
              <tr key={d.id} className="row-link" tabIndex={0} role="link" aria-label={`Open ${KIND[d.kind].one.toLowerCase()} ${d.label}, ${[...new Set(d.parties)].join(", ")}`}
                onClick={() => onOpen(d.id)} onKeyDown={(k) => (k.key === "Enter" || k.key === " ") && (k.preventDefault(), onOpen(d.id))}>
                <td>
                  <span className="cell-main mono">{d.label}</span>
                  <div className="cell-sub">{KIND[d.kind].one}{d.offline ? " · from a phone offline" : ""}</div>
                </td>
                <td className="num">{dmy(d.doc_date)}{d.valid_until ? <div className="cell-sub">Valid to {dmy(d.valid_until)}</div> : null}</td>
                <td>
                  <div className="cell-main">{[...new Set(d.parties)].join(", ") || "—"}</div>
                  <div className="cell-sub">{d.salesperson?.name ?? d.created_by.name}</div>
                  {showReasons && d.approval_reasons.length ? <ul className="reason-list">{d.approval_reasons.map((r, i) => <li key={i}>{reasonText(r)}</li>)}</ul> : null}
                </td>
                <td>{d.companies.filter(Boolean).join(", ")}</td>
                <td className="num-col"><Money paise={d.totals?.with_gst} /></td>
                <td><div className="badge-stack"><StatusBadge status={d.status} expired={d.expired} replaced={replaced(d)} /><ProgressBadge p={d.progress} status={d.status} /><DispatchProgressBadge p={d.dispatch_progress} status={d.status} /></div></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ul className="sales-cards">
        {docs.map((d) => (
          <li key={d.id}>
            <button type="button" className="sales-card" onClick={() => onOpen(d.id)}>
              <span className="sales-card-top">
                <span className="cell-main mono">{d.label}</span>
                <Money paise={d.totals?.with_gst} />
              </span>
              <span className="cell-main">{[...new Set(d.parties)].join(", ") || "—"}</span>
              <span className="cell-sub">{dmy(d.doc_date)} · {d.companies.filter(Boolean).join(", ")}</span>
              {showReasons && d.approval_reasons.length ? <span className="cell-sub">{d.approval_reasons.map(reasonText).join(" · ")}</span> : null}
              <span className="badge-stack"><StatusBadge status={d.status} expired={d.expired} replaced={replaced(d)} /><ProgressBadge p={d.progress} status={d.status} /><DispatchProgressBadge p={d.dispatch_progress} status={d.status} /></span>
            </button>
          </li>
        ))}
      </ul>
    </>
  );
}

// ---------- companies ----------

export type SellCo = { id: string; name: string; create: boolean; seesPrices: boolean; tally: boolean };

/** Every company of the organisation this person works in, with what they may do in each.
 *  The server checks again on every save; this only decides what the form offers. */
export function useCompanies(): { cos: SellCo[] | null; error: string | null } {
  const s = useSession();
  const [cos, setCos] = useState<SellCo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = s.sameOrg.map((w) => w.id).join(",");
  useEffect(() => {
    let live = true;
    const list = s.sameOrg.length ? s.sameOrg : [s.workspace];
    Promise.all(
      list.map(async (w) => {
        const perms = w.id === s.workspaceId ? s.perms : (await bridge.api<{ permissions: Perm[] }>("GET", `/w/${w.id}/me/permissions`).catch(() => ({ permissions: [] as Perm[] }))).permissions;
        const has = (m: string, a: string) => perms.some((p) => p.module === m && p.action === a);
        return { id: w.id, name: w.name, create: has("sales", "create"), seesPrices: has("prices", "view"), tally: has("tally", "view") };
      }),
    ).then(
      (r) => live && (setCos(r), setError(null)),
      (e) => live && setError((e as Error).message),
    );
    return () => {
      live = false;
    };
  }, [key, s.workspaceId]); // eslint-disable-line react-hooks/exhaustive-deps
  return { cos, error };
}

// ---------- a product search for one company ----------

export type ProductHit = { id: string; name: string; unit: string | null; brand: string | null };

export function CompanyProductPicker({ ws, onPick, autoFocus, label = "Product" }: { ws: string; onPick: (p: ProductHit) => void; autoFocus?: boolean; label?: string }) {
  const id = useId();
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<ProductHit[]>([]);
  const [active, setActive] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const dq = useDebounced(q.trim(), 200);
  useEffect(() => {
    if (dq.length < 1) return setHits([]);
    let live = true;
    bridge.api<{ products: ProductHit[] }>("GET", `/w/${ws}/products?limit=8&q=${encodeURIComponent(dq)}`).then(
      (r) => live && (setHits(r.products), setActive(0), setErr(null)),
      (e) => live && setErr((e as Error).message),
    );
    return () => {
      live = false;
    };
  }, [dq, ws]);
  const pick = (p: ProductHit) => (onPick(p), setQ(""), setHits([]));
  return (
    <div className="search picker">
      <Icon name="search" size={16} />
      <input id={id} className="input" role="combobox" aria-label={label} aria-expanded={hits.length > 0} aria-controls={`${id}-list`} autoComplete="off" autoFocus={autoFocus}
        aria-autocomplete="list" aria-activedescendant={hits[active] ? `${id}-opt-${active}` : undefined}
        placeholder="Type a product name, other name or barcode" value={q} onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(hits.length - 1, a + 1)));
          else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
          else if (e.key === "Enter" && hits[active]) (e.preventDefault(), pick(hits[active]));
        }} />
      {hits.length ? (
        <ul id={`${id}-list`} role="listbox" className="search-results">
          {hits.map((h, i) => (
            <li key={h.id} id={`${id}-opt-${i}`} role="option" aria-selected={i === active} className="search-hit" onMouseDown={(e) => (e.preventDefault(), pick(h))}>
              <span className="cell-main">{h.name}</span>
              {h.brand ? <span className="cell-sub">{h.brand}</span> : null}
            </li>
          ))}
        </ul>
      ) : dq && err ? <p className="field-error">{err}</p> : null}
    </div>
  );
}

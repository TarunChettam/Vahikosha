// Choose a name from a company's Tally copy: a stock item or a ledger. Searches as you type
// (the same lists the Tally section shows). A role that cannot list Tally names types the name
// exactly as in Tally; the server checks it on Save either way.

import { useEffect, useId, useState } from "react";
import { bridge } from "../../../bridge";
import { Icon } from "../../../ui/kit";
import { useDebounced } from "../../../ui/list";

type Hit = { guid: string; name: string; parent: string | null; gstin?: string | null; unit?: string | null };

export function TallyPicker({ ws, kind, value, onChange, label, disabled, invalid, placeholder, describedBy }: {
  ws: string | null;
  kind: "stock-items" | "ledgers";
  value: string | null;
  onChange: (name: string | null) => void;
  label: string;
  disabled?: boolean;
  invalid?: boolean;
  placeholder?: string;
  describedBy?: string;
}) {
  const id = useId();
  const [text, setText] = useState(value ?? "");
  const [open, setOpen] = useState(false);
  const [hits, setHits] = useState<Hit[]>([]);
  const [active, setActive] = useState(0);
  const [denied, setDenied] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => setText(value ?? ""), [value]);
  const dq = useDebounced(text.trim(), 200);
  useEffect(() => {
    if (!open || !ws || denied || dq === (value ?? "")) return setHits([]);
    let live = true;
    bridge.api<{ stock_items?: Hit[]; ledgers?: Hit[] }>("GET", `/w/${encodeURIComponent(ws)}/tally/${kind}?limit=8&q=${encodeURIComponent(dq)}`).then(
      (r) => live && (setHits((kind === "ledgers" ? r.ledgers : r.stock_items) ?? []), setActive(0), setErr(null)),
      (e) => {
        if (!live) return;
        if ((e as { status?: number }).status === 403) setDenied(true);
        else setErr((e as Error).message);
      },
    );
    return () => {
      live = false;
    };
  }, [dq, ws, kind, open, denied, value]);

  const pick = (h: Hit) => {
    setText(h.name);
    setHits([]);
    setOpen(false);
    if (h.name !== value) onChange(h.name);
  };
  /** Leaving the box: an emptied box clears the name; otherwise a name must be picked from the
   *  list (a role that cannot list Tally names types it, and the server checks it on Save). */
  const commit = () => {
    setOpen(false);
    setHits([]);
    const t = text.trim();
    if (t === (value ?? "")) return;
    if (!t || denied) onChange(t || null);
    else setText(value ?? "");
  };
  const what = kind === "ledgers" ? "ledger" : "stock item";
  return (
    <div className="search picker pb-picker-box">
      <Icon name="search" size={16} />
      <input id={id} className="input" role="combobox" aria-label={label} aria-expanded={hits.length > 0} aria-controls={`${id}-list`} autoComplete="off"
        aria-autocomplete="list" aria-activedescendant={hits[active] ? `${id}-opt-${active}` : undefined} aria-invalid={invalid || undefined} aria-describedby={describedBy}
        disabled={disabled || !ws} placeholder={!ws ? "Choose the company first" : placeholder ?? `Type a Tally ${what} name`} value={text}
        title={denied ? `Your role cannot list Tally names here. Type the ${what} exactly as it is in Tally.` : undefined}
        onFocus={() => setOpen(true)}
        onChange={(e) => (setText(e.target.value), setOpen(true))}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(hits.length - 1, a + 1)));
          else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
          else if (e.key === "Enter") (e.preventDefault(), hits[active] ? pick(hits[active]!) : commit());
          else if (e.key === "Escape" && hits.length) (e.preventDefault(), e.stopPropagation(), setHits([]));
        }} />
      {hits.length ? (
        <ul id={`${id}-list`} role="listbox" className="search-results">
          {hits.map((h, i) => (
            <li key={h.guid} id={`${id}-opt-${i}`} role="option" aria-selected={i === active} className="search-hit" onMouseDown={(e) => (e.preventDefault(), pick(h))}>
              <span className="cell-main">{h.name}</span>
              <span className="cell-sub">{[h.parent, h.gstin, h.unit].filter(Boolean).join(" · ")}</span>
            </li>
          ))}
        </ul>
      ) : err && open ? <p className="field-error">{err}</p> : null}
    </div>
  );
}

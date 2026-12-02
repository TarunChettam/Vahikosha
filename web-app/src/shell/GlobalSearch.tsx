import { RefObject, useEffect, useId, useState } from "react";
import { bridge } from "../bridge";
import { Icon } from "../ui/kit";
import { useDebounced } from "../ui/list";
import { useSession } from "./session";

type Hit = { id: string; name: string; phone: string | null; gstin: string | null; roles: string[] };

/** The search box in the top bar. Finds parties by name, phone, GSTIN or contact (Ctrl K). */
export function GlobalSearch({ inputRef }: { inputRef: RefObject<HTMLInputElement | null> }) {
  const s = useSession();
  const listId = useId();
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<Hit[]>([]);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const dq = useDebounced(q.trim(), 200);

  useEffect(() => {
    if (dq.length < 2) return setHits([]);
    let live = true;
    bridge
      .api<{ parties: Hit[] }>("GET", s.ws(`/search?q=${encodeURIComponent(dq)}`))
      .then((r) => live && (setHits(r.parties), setActive(0)))
      .catch(() => live && setHits([]));
    return () => {
      live = false;
    };
  }, [dq, s]);

  const pick = (h: Hit) => {
    s.openParty(h.id);
    setQ("");
    setOpen(false);
    inputRef.current?.blur();
  };
  const show = open && dq.length >= 2;

  return (
    <div className="search search-global">
      <Icon name="search" size={16} />
      <label className="sr-only" htmlFor="global-search">Search parties</label>
      <input
        id="global-search"
        ref={inputRef}
        className="input"
        placeholder="Search parties"
        autoComplete="off"
        role="combobox"
        aria-expanded={show}
        aria-controls={listId}
        aria-activedescendant={show && hits[active] ? `${listId}-${active}` : undefined}
        value={q}
        onChange={(e) => (setQ(e.target.value), setOpen(true))}
        onFocus={() => setOpen(true)}
        onBlur={() => setTimeout(() => setOpen(false), 150)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(hits.length - 1, a + 1)));
          else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
          else if (e.key === "Enter" && hits[active]) (e.preventDefault(), pick(hits[active]));
          else if (e.key === "Escape") setOpen(false);
        }}
      />
      <kbd>Ctrl K</kbd>
      {show ? (
        <ul id={listId} role="listbox" className="search-results">
          {hits.length === 0 ? <li className="search-empty muted" role="option" aria-selected={false}>No party found</li> : hits.map((h, i) => (
            <li
              key={h.id}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === active}
              className="search-hit"
              onMouseDown={(e) => (e.preventDefault(), pick(h))}
              onMouseEnter={() => setActive(i)}
            >
              <span className="cell-main">{h.name}</span>
              <span className="cell-sub">{[h.phone, h.gstin].filter(Boolean).join(" · ") || h.roles.join(", ")}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

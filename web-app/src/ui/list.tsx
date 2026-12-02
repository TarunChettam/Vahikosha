// Building blocks for long lists: a debounced search box and a pager.

import { useEffect, useId, useState } from "react";
import { Button, Icon } from "./kit";

export function useDebounced<T>(v: T, ms = 250) {
  const [d, setD] = useState(v);
  useEffect(() => {
    const t = setTimeout(() => setD(v), ms);
    return () => clearTimeout(t);
  }, [v, ms]);
  return d;
}

export function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  const id = useId();
  return (
    <div className="search">
      <Icon name="search" size={16} />
      <label className="sr-only" htmlFor={id}>{placeholder}</label>
      <input id={id} className="input" type="search" value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

export function Pager({ offset, limit, total, onChange }: { offset: number; limit: number; total: number; onChange: (o: number) => void }) {
  if (total <= limit) return <p className="muted">{total.toLocaleString("en-IN")} shown</p>;
  return (
    <div className="toolbar">
      <p className="muted">{offset + 1} to {Math.min(offset + limit, total)} of {total.toLocaleString("en-IN")}</p>
      <div style={{ display: "flex", gap: 8 }}>
        <Button size="sm" icon="back" disabled={offset === 0} onClick={() => onChange(Math.max(0, offset - limit))}>Previous</Button>
        <Button size="sm" icon="forward" disabled={offset + limit >= total} onClick={() => onChange(offset + limit)}>Next</Button>
      </div>
    </div>
  );
}

/** A row of toggle buttons that act as one choice (side, view, by). */
export function Segmented<T extends string>({ options, value, onChange, label }: { options: { id: T; label: string }[]; value: T; onChange: (v: T) => void; label: string }) {
  return (
    <div className="segmented" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.id} type="button" aria-pressed={o.id === value} onClick={() => onChange(o.id)}>{o.label}</button>
      ))}
    </div>
  );
}

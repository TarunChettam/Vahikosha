// An ordered list of stops with Move up, Move down and Remove buttons. Works with the keyboard
// alone: after a move, focus stays on the same button of the moved stop (or its other arrow when
// it reached an end), and a screen reader hears where it went.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { Button } from "../../../ui/kit";
import { movedText } from "./logic";

export type OrderedItem = { key: string; name: string; sub?: ReactNode; badge?: ReactNode; locked?: string | null };

export function OrderedStops({ items, label, editable, onMove, onRemove }: {
  items: OrderedItem[]; label: string; editable: boolean; onMove: (i: number, dir: -1 | 1) => void; onRemove: (i: number) => void;
}) {
  const list = useRef<HTMLOListElement>(null);
  const [focus, setFocus] = useState<{ key: string; dir: -1 | 1 } | null>(null);
  const [said, setSaid] = useState("");
  useEffect(() => {
    if (!focus || !list.current) return;
    const row = list.current.querySelector<HTMLElement>(`[data-k="${CSS.escape(focus.key)}"]`);
    const want = row?.querySelector<HTMLButtonElement>(`button[data-dir="${focus.dir}"]:not([disabled])`) ?? row?.querySelector<HTMLButtonElement>("button[data-dir]:not([disabled])");
    want?.focus();
    setFocus(null);
  }, [focus, items]);
  const move = (i: number, dir: -1 | 1) => {
    const it = items[i];
    if (!it) return;
    onMove(i, dir);
    setFocus({ key: it.key, dir });
    setSaid(movedText(it.name, i + dir, items.length));
  };
  const remove = (i: number) => {
    const it = items[i];
    if (!it) return;
    onRemove(i);
    setSaid(`${it.name} removed`);
    // Focus the next stop's Remove (or the previous one) so the keyboard does not fall to the page.
    const next = items[i + 1] ?? items[i - 1];
    requestAnimationFrame(() => {
      if (!next || !list.current) return;
      list.current.querySelector<HTMLButtonElement>(`[data-k="${CSS.escape(next.key)}"] button[data-remove]`)?.focus();
    });
  };
  return (
    <>
      <ol className="vs-order" ref={list} aria-label={label}>
        {items.map((it, i) => (
          <li key={it.key} className="vs-order-row" data-k={it.key}>
            <span className="vs-order-n" aria-hidden>{i + 1}</span>
            <div className="vs-order-main">
              <span className="cell-main">{it.name} {it.badge}</span>
              {it.sub ? <span className="cell-sub">{it.sub}</span> : null}
            </div>
            {editable ? (
              <div className="vs-order-tools">
                <Button size="sm" variant="ghost" icon="expand" data-dir={-1} className="vs-up" aria-label={`Move ${it.name} up`} title="Move up" disabled={i === 0} onClick={() => move(i, -1)} />
                <Button size="sm" variant="ghost" icon="expand" data-dir={1} className="vs-down" aria-label={`Move ${it.name} down`} title="Move down" disabled={i === items.length - 1} onClick={() => move(i, 1)} />
                <Button size="sm" variant="ghost" icon="close" data-remove aria-label={it.locked ? `${it.name} stays: ${it.locked}` : `Remove ${it.name}`} title={it.locked ?? "Remove"} disabled={!!it.locked} onClick={() => remove(i)} />
              </div>
            ) : null}
          </li>
        ))}
      </ol>
      <p className="sr-only" aria-live="polite">{said}</p>
    </>
  );
}

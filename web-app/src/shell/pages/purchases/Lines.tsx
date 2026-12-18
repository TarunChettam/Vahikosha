// The bill's lines with every column the bill had, the supplier's own columns included, headed
// as printed. Each column's meaning can be changed (the values move with it, see remapColumn).
// Goods lines take a Tally stock item, expense lines a Tally ledger. Cells the reader was unsure
// of, and lines a check names, are marked. A dense table on a PC, one card per line on a phone.

import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, Icon } from "../../../ui/kit";
import { cellText, columnsToShow, emptyLine, FIELD_LABEL, FIELDS, firstOf, NUMERIC, remapColumn, renumber, setCell, unsureKey } from "./logic";
import { TallyPicker } from "./TallyPicker";
import type { BillKind, Column, Field, Line } from "./types";

type Props = {
  kind: BillKind;
  lines: Line[];
  columns: Column[];
  ws: string | null;
  editable: boolean;
  flags: Map<number, "block" | "warn">;
  onChange: (lines: Line[], columns?: Column[], notes?: string[]) => void;
};

/** One cell: its own text while typing, put into the line on leaving it (or Enter). */
function CellInput({ line, col, columns, label, editable, onLine }: { line: Line; col: Column; columns: Column[]; label: string; editable: boolean; onLine: (l: Line) => void }) {
  const shown = cellText(line, col, columns);
  const [text, setText] = useState(shown);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => (setText(shown), setErr(null)), [shown]);
  const unsure = line.unsure.includes(unsureKey(col));
  const sharedTax = col.field !== "extra" && firstOf(columns, col.field, col.heading) !== columns.indexOf(col);
  if (sharedTax) return <span className="cell-sub" title={`Added into the first "${FIELD_LABEL[col.field]}" column`}>with {columns[firstOf(columns, col.field)]!.heading}</span>;
  const commit = () => {
    if (text === shown) return;
    const r = setCell(line, col, text, columns);
    if ("error" in r) return setErr(r.error);
    setErr(null);
    onLine(r.line);
  };
  return (
    <span className={`pb-cell${unsure ? " pb-unsure" : ""}`}>
      <input className={`input${NUMERIC.has(col.field) ? " num" : ""}`} aria-label={label} value={text} readOnly={!editable} aria-invalid={err ? true : undefined}
        title={err ?? (unsure ? `The reader was unsure of this value${text ? ` (${text})` : ""}. Check it against the bill.` : text || undefined)}
        inputMode={NUMERIC.has(col.field) && col.field !== "discount" && col.field !== "qty" ? "decimal" : undefined}
        onChange={(e) => setText(e.target.value)} onBlur={commit} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), commit())} />
      {err ? <span className="field-error pb-cell-error" role="alert">{err}</span> : unsure ? <span className="sr-only">Unsure, check it.</span> : null}
    </span>
  );
}

function MeaningSelect({ col, index, editable, onPick }: { col: Column; index: number; editable: boolean; onPick: (i: number, f: Field) => void }) {
  return (
    <select className="input select pb-meaning" aria-label={`What "${col.heading}" means`} title={FIELD_LABEL[col.field]} value={col.field} disabled={!editable} onChange={(e) => onPick(index, e.target.value as Field)}>
      {FIELDS.map((f) => <option key={f} value={f}>{FIELD_LABEL[f]}</option>)}
    </select>
  );
}

/** Where the Tally name came from, or that one is needed: a full sentence on a phone card, a
 *  mark beside the box in the PC table (the sentence in its title and for screen readers). */
function itemHint(goods: boolean, line: Line, value: string | null): { full: string; need: boolean } | null {
  if (goods && line.stock_item && line.stock_item_source === "map") return { full: "Remembered for this supplier", need: false };
  if (goods && line.stock_item && line.stock_item_source === "name") return { full: "Same name in Tally", need: false };
  if (!value) return { full: goods ? "Choose the stock item" : "Choose the ledger", need: true };
  return null;
}

function ItemCell({ kind, line, ws, editable, onLine, flagged, compact }: { kind: BillKind; line: Line; ws: string | null; editable: boolean; onLine: (l: Line) => void; flagged: boolean; compact?: boolean }) {
  const goods = kind === "goods";
  const value = goods ? line.stock_item : line.ledger;
  const hint = itemHint(goods, line, value);
  return (
    <div className={`pb-item${compact ? " pb-item-compact" : ""}`}>
      <TallyPicker ws={ws} kind={goods ? "stock-items" : "ledgers"} value={value} disabled={!editable} invalid={flagged && !value}
        label={`${goods ? "Tally stock item" : "Tally expense ledger"} for line ${line.line_no}`}
        onChange={(name) => onLine(goods ? { ...line, stock_item: name, stock_item_source: "person" } : { ...line, ledger: name })} />
      {hint && compact ? (
        <span className={`cell-sub pb-item-hint${hint.need ? " pb-need" : ""}`} title={hint.full}>
          {hint.need ? <span aria-hidden>Choose</span> : <Icon name="status-info" size={16} />}<span className="sr-only">{hint.full}</span>
        </span>
      ) : hint ? <span className={`cell-sub${hint.need ? " pb-need" : ""}`}>{hint.full}</span> : null}
    </div>
  );
}

/** Whether the table has columns out of sight to the left or right, so the screen can say so. */
function useSideScroll() {
  const ref = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState({ left: false, right: false });
  const look = useCallback(() => {
    const el = ref.current;
    if (!el) return;
    const left = el.scrollLeft > 2;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setMore((m) => (m.left === left && m.right === right ? m : { left, right }));
  }, []);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    look();
    el.addEventListener("scroll", look, { passive: true });
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(look);
    ro?.observe(el);
    if (el.firstElementChild) ro?.observe(el.firstElementChild);
    return () => {
      el.removeEventListener("scroll", look);
      ro?.disconnect();
    };
  }, [look]);
  return { ref, more };
}

export function Lines({ kind, lines, columns, ws, editable, flags, onChange }: Props) {
  const cols = columnsToShow(columns);
  const side = useSideScroll();
  const setLine = (l: Line) => onChange(lines.map((x) => (x.line_no === l.line_no ? l : x)));
  const remap = (i: number, f: Field) => {
    const r = remapColumn(lines, cols, i, f);
    onChange(r.lines, r.columns, r.notes);
  };
  const add = () => onChange([...lines, emptyLine(lines.length + 1)]);
  const remove = (n: number) => onChange(renumber(lines.filter((l) => l.line_no !== n)));
  const itemHead = kind === "goods" ? "Tally stock item" : "Tally expense ledger";
  const rowClass = (l: Line) => {
    const f = flags.get(l.line_no);
    return f === "block" ? "pb-row-block" : f === "warn" ? "pb-row-warn" : l.unsure.length ? "pb-row-unsure" : "";
  };

  return (
    <div className="pb-lines">
      {/* PC: every printed column, with what it means under its heading. */}
      <div className="pb-lines-table">
        {side.more.right || side.more.left ? (
          <p className="cell-sub pb-scroll-hint" aria-hidden>
            <Icon name="status-info" size={16} /> {side.more.right ? "More columns to the right: scroll the table sideways (Shift + mouse wheel)." : "More columns to the left: scroll the table back."}
          </p>
        ) : null}
        <div className={`pb-lines-frame${side.more.left ? " pb-more-left" : ""}${side.more.right ? " pb-more-right" : ""}`}>
          <div className="table-wrap pb-lines-scroll" ref={side.ref}>
            <table className="table table-compact">
              <thead>
                <tr>
                  <th scope="col" className="pb-no">#</th>
                  {cols.map((c, i) => (
                    <th key={`${c.heading}-${i}`} scope="col" className={`pb-col-${c.field}`}>
                      <span className="pb-heading" title="As printed on the bill">{c.heading}</span>
                      <MeaningSelect col={c} index={i} editable={editable} onPick={remap} />
                    </th>
                  ))}
                  <th scope="col" className="pb-item-col">{itemHead}</th>
                  {editable ? <th scope="col" className="pb-remove-col"><span className="sr-only">Remove</span></th> : null}
                </tr>
              </thead>
              <tbody>
                {lines.map((l) => (
                  <tr key={l.line_no} className={rowClass(l)}>
                    <td className="pb-no num">{l.line_no}{flags.get(l.line_no) ? <span className="sr-only"> (see the checks)</span> : null}</td>
                    {cols.map((c, i) => (
                      <td key={`${c.heading}-${i}`} className={`pb-col-${c.field}`}>
                        <CellInput line={l} col={c} columns={cols} editable={editable} label={`Line ${l.line_no}, ${c.heading}`} onLine={setLine} />
                      </td>
                    ))}
                    <td className="pb-item-col"><ItemCell kind={kind} line={l} ws={ws} editable={editable} onLine={setLine} flagged={!!flags.get(l.line_no)} compact /></td>
                    {editable ? (
                      <td className="pb-remove"><button type="button" className="icon-btn" aria-label={`Remove line ${l.line_no}`} onClick={() => remove(l.line_no)}><Icon name="delete" size={16} /></button></td>
                    ) : null}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      </div>

      {/* Phone: what each column means, then one card per line. */}
      <div className="pb-lines-phone">
        <details className="pb-meanings">
          <summary>What the {cols.length} columns mean</summary>
          <ul className="plain-list">
            {cols.map((c, i) => (
              <li key={`${c.heading}-${i}`} className="pb-meaning-row">
                <span className="cell-main">{c.heading}</span>
                <MeaningSelect col={c} index={i} editable={editable} onPick={remap} />
              </li>
            ))}
          </ul>
        </details>
        <ol className="pb-line-cards">
          {lines.map((l) => (
            <li key={l.line_no} className={`pb-line-card ${rowClass(l)}`}>
              <div className="pb-line-card-top">
                <span className="cell-main">Line {l.line_no}</span>
                {flags.get(l.line_no) === "block" ? <Badge tone="danger">Needs fixing</Badge> : flags.get(l.line_no) === "warn" ? <Badge tone="warning">Check</Badge> : l.unsure.length ? <Badge tone="warning">Unsure</Badge> : null}
                {editable ? <Button size="sm" variant="ghost" icon="delete" onClick={() => remove(l.line_no)} aria-label={`Remove line ${l.line_no}`}>Remove</Button> : null}
              </div>
              <div className="pb-line-grid">
                {cols.map((c, i) => (
                  <label key={`${c.heading}-${i}`} className={`pb-line-field${c.field === "description" ? " pb-line-wide" : ""}`}>
                    <span className="line-label">{c.heading}</span>
                    <CellInput line={l} col={c} columns={cols} editable={editable} label={`Line ${l.line_no}, ${c.heading}`} onLine={setLine} />
                  </label>
                ))}
              </div>
              <div className="pb-line-field">
                <span className="line-label">{itemHead}</span>
                <ItemCell kind={kind} line={l} ws={ws} editable={editable} onLine={setLine} flagged={!!flags.get(l.line_no)} />
              </div>
            </li>
          ))}
        </ol>
      </div>
      {!lines.length ? <p className="muted">No lines yet.{editable ? " Add each line of the bill." : ""}</p> : null}
      {editable ? <div><Button size="sm" icon="add" onClick={add}>Add line</Button></div> : null}
    </div>
  );
}

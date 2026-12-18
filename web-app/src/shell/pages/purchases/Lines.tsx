// The bill's lines with every column the bill had, the supplier's own columns included, headed
// as printed. Each column's meaning can be changed (the values move with it, see remapColumn).
// Goods lines take a Tally stock item, expense lines a Tally ledger. Cells the reader was unsure
// of, and lines a check names, are marked. A dense table on a PC, one card per line on a phone.

import { useEffect, useState } from "react";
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
        title={err ?? (unsure ? "The reader was unsure of this value. Check it against the bill." : undefined)}
        inputMode={NUMERIC.has(col.field) && col.field !== "discount" && col.field !== "qty" ? "decimal" : undefined}
        onChange={(e) => setText(e.target.value)} onBlur={commit} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), commit())} />
      {err ? <span className="field-error pb-cell-error" role="alert">{err}</span> : unsure ? <span className="sr-only">Unsure, check it.</span> : null}
    </span>
  );
}

function MeaningSelect({ col, index, editable, onPick }: { col: Column; index: number; editable: boolean; onPick: (i: number, f: Field) => void }) {
  return (
    <select className="input select pb-meaning" aria-label={`What "${col.heading}" means`} value={col.field} disabled={!editable} onChange={(e) => onPick(index, e.target.value as Field)}>
      {FIELDS.map((f) => <option key={f} value={f}>{FIELD_LABEL[f]}</option>)}
    </select>
  );
}

function ItemCell({ kind, line, ws, editable, onLine, flagged }: { kind: BillKind; line: Line; ws: string | null; editable: boolean; onLine: (l: Line) => void; flagged: boolean }) {
  const goods = kind === "goods";
  const value = goods ? line.stock_item : line.ledger;
  return (
    <div className="pb-item">
      <TallyPicker ws={ws} kind={goods ? "stock-items" : "ledgers"} value={value} disabled={!editable} invalid={flagged && !value}
        label={`${goods ? "Tally stock item" : "Tally expense ledger"} for line ${line.line_no}`}
        onChange={(name) => onLine(goods ? { ...line, stock_item: name, stock_item_source: "person" } : { ...line, ledger: name })} />
      {goods && line.stock_item && line.stock_item_source === "map" ? <span className="cell-sub">Remembered for this supplier</span>
        : goods && line.stock_item && line.stock_item_source === "name" ? <span className="cell-sub">Same name in Tally</span>
        : !value ? <span className="cell-sub pb-need">{goods ? "Choose the stock item" : "Choose the ledger"}</span> : null}
    </div>
  );
}

export function Lines({ kind, lines, columns, ws, editable, flags, onChange }: Props) {
  const cols = columnsToShow(columns);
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
      <div className="table-wrap pb-lines-table">
        <table className="table table-compact">
          <thead>
            <tr>
              <th scope="col" className="pb-no">#</th>
              {cols.map((c, i) => (
                <th key={`${c.heading}-${i}`} scope="col">
                  <span className="pb-heading" title="As printed on the bill">{c.heading}</span>
                  <MeaningSelect col={c} index={i} editable={editable} onPick={remap} />
                </th>
              ))}
              <th scope="col" className="pb-item-col">{itemHead}</th>
              {editable ? <th scope="col"><span className="sr-only">Remove</span></th> : null}
            </tr>
          </thead>
          <tbody>
            {lines.map((l) => (
              <tr key={l.line_no} className={rowClass(l)}>
                <td className="pb-no num">{l.line_no}{flags.get(l.line_no) ? <span className="sr-only"> (see the checks)</span> : null}</td>
                {cols.map((c, i) => (
                  <td key={`${c.heading}-${i}`}>
                    <CellInput line={l} col={c} columns={cols} editable={editable} label={`Line ${l.line_no}, ${c.heading}`} onLine={setLine} />
                  </td>
                ))}
                <td className="pb-item-col"><ItemCell kind={kind} line={l} ws={ws} editable={editable} onLine={setLine} flagged={!!flags.get(l.line_no)} /></td>
                {editable ? (
                  <td><button type="button" className="icon-btn" aria-label={`Remove line ${l.line_no}`} onClick={() => remove(l.line_no)}><Icon name="delete" size={16} /></button></td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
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
                  <label key={`${c.heading}-${i}`} className="pb-line-field">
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

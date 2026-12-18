// Smoke tests: the session-free pieces render on the server side without throwing, and show every
// printed column (custom ones too) with its meaning, the unsure marks and the Tally item hints.

import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { SessionContext, type Session } from "../../session";
import { BillHeader, Totals } from "./BillForm";
import { emptyLine, headerOf } from "./logic";
import { Lines } from "./Lines";
import { PagePicker } from "./PagePicker";
import type { Bill, Column, Line } from "./types";

const cols: Column[] = [
  { heading: "Item", field: "description" },
  { heading: "Qty", field: "qty" },
  { heading: "Shade", field: "colour" },
  { heading: "Warranty Code", field: "extra" },
  { heading: "CGST", field: "tax" },
  { heading: "SGST", field: "tax" },
];
const l: Line = { ...emptyLine(1), description: "Ceiling Fan", qty: 10_000, unit: "Nos", tax: 23_750, extra: { colour: "Brown", "Warranty Code": "W-17" }, unsure: ["colour"], stock_item: "Fan 1200", stock_item_source: "map" };

describe("lines table", () => {
  it("shows every printed column with its meaning, unsure cells and remembered items", () => {
    const html = renderToStaticMarkup(createElement(Lines, { kind: "goods", lines: [l, { ...emptyLine(2), description: "Regulator" }], columns: cols, ws: "ws1", editable: true, flags: new Map([[2, "block" as const]]), onChange: () => undefined }));
    for (const h of ["Item", "Qty", "Shade", "Warranty Code", "CGST", "SGST"]) expect(html).toContain(h);
    expect(html).toContain('value="W-17"');
    expect(html).toContain('value="10 Nos"');
    expect(html).toContain("with CGST");
    expect(html).toContain("pb-unsure");
    expect(html).toContain("Remembered for this supplier");
    expect(html).toContain("Choose the stock item");
    expect(html).toContain("pb-row-block");
    expect(html).toContain("Other (kept as printed)");
    expect(html).toContain("Add line");
  });
  it("keeps the PC table dense (one-word hints with the sentence for screen readers) and the description full width on a phone card", () => {
    const html = renderToStaticMarkup(createElement(Lines, { kind: "goods", lines: [l], columns: cols, ws: "ws1", editable: true, flags: new Map(), onChange: () => undefined }));
    expect(html).toContain("pb-item-compact");
    expect(html).toContain('title="Remembered for this supplier"');
    expect(html).toContain("pb-line-wide");
    expect(html).toContain("pb-col-description");
  });
  it("offers the usual columns and an expense ledger when the bill had none, read-only when not editable", () => {
    const html = renderToStaticMarkup(createElement(Lines, { kind: "expense", lines: [], columns: [], ws: null, editable: false, flags: new Map(), onChange: () => undefined }));
    expect(html).toContain("Tally expense ledger");
    expect(html).toContain("Taxable");
    expect(html).not.toContain("Add line");
  });
});

describe("page picker", () => {
  it("offers the camera and files, photos only when offline", () => {
    const html = renderToStaticMarkup(createElement(PagePicker, { pages: [], onChange: () => undefined, photosOnly: true }));
    expect(html).toContain('capture="environment"');
    expect(html).toContain("Take photo of the bill");
    expect(html).toContain("Choose photos");
    expect(html).not.toContain("application/pdf");
  });
});

describe("bill header and totals", () => {
  const session = { workspaceId: "ws1", workspace: { id: "ws1", name: "Sharma Traders", role_code: "accountant", role_name: "Accountant" }, sameOrg: [{ id: "ws1", name: "Sharma Traders", role_code: "accountant", role_name: "Accountant" }] } as unknown as Session;
  const bill = {
    id: "b1", status: "to_check", kind: "goods", company: { id: "ws1", name: "Sharma Traders" }, supplier_name: "Fan House", supplier_gstin: "29ABCDE1234F1Z5", supplier_ledger: null,
    bill_no: "INV/42", bill_date: "2026-12-10", total: 1_180_000, page_count: 1, checks_summary: { block: 1, warn: 0 }, created_by: { id: "u1", name: "Ravi" }, created_at: 1, version: 1,
    source: "camera", entry_workspace: { id: "ws1", name: "Sharma Traders" }, buyer_gstin: "29AAAAA0000A1Z5", irn: null, from_qr: true,
    qr: { SellerGstin: "29ABCDE1234F1Z5", DocNo: "INV/42", DocDt: "10/12/2026" }, taxable: 1_000_000, cgst: 90_000, sgst: 90_000, igst: null, cess: null, other_charges: null,
    round_off: null, godown: "Main", godowns: ["Main", "Back"], notes: null, checked: null, ready: null, discarded: null,
    read: { started_at: 1, started_by: null, read_at: 2, model: "claude-opus-5-5", error: null }, unsure_fields: ["total"], columns: [], lines: [{ ...emptyLine(1), taxable: 1_000_000 }],
    checks: [], files: [], offline: false, written_at: null, updated_at: 2, can: { edit: true, read: true, add_pages: true, ready: true, reopen: false, discard: true },
  } as Bill;
  it("marks QR fields and unsure amounts, and adds up the totals", () => {
    const h = headerOf(bill);
    const html = renderToStaticMarkup(createElement(SessionContext.Provider, { value: session },
      createElement(BillHeader, { bill, h, set: () => undefined, editable: true, onCompany: () => undefined }),
      createElement(Totals, { bill, h, lines: bill.lines, set: () => undefined, editable: true })));
    expect(html.match(/Read from QR/g)).toHaveLength(3);
    expect(html).toContain("Unsure");
    expect(html).toContain("Godown");
    expect(html).toContain("Supplier ledger in Tally");
    expect(html).toContain('value="11,800.00"');
    expect(html).toContain("Matches the taxable value");
    expect(html).toContain("Matches the bill total");
  });
});

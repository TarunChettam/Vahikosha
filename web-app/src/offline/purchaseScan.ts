// A supplier bill scanned with no signal (Purchases P1). The bill, its page photos and the
// "read it" step are kept in the encrypted outbox and sent in that order when the phone is back
// online (see outbox.ts). Every ID is made on the phone and reused on every resend, so the server
// keeps one bill and one file per page however many times they are sent.
//
// The pages are shrunk and saved again as JPEG first (no EXIF, so no location), exactly as online.
// Kept free of React and IndexedDB so it can be tested.

import { indiaDate, type OutboxData, type OutboxItem } from "./outbox";
import { photoBody, photoItemFor, withPhoto, type PhotoTarget } from "./photos";

export type ScanPage = { id: string; file_name: string; size: number; width: number | null; height: number | null };

/** The id of the "read it" item of a bill: made from the bill's own id, so it is the same on every save. */
export const readItemId = (billId: string) => `${billId}-read`;

/** The outbox items for one scanned bill, in the order they must reach the server. */
export function purchaseScanItems(
  billId: string,
  company: { id: string; name: string },
  pages: ScanPage[],
  now: number,
  opts: { kind?: "goods" | "expense"; source?: "camera" | "upload" } = {},
): OutboxItem[] {
  const party = { id: "", name: company.name };
  const n = pages.length;
  const create: OutboxItem = {
    id: billId, type: "purchase_bill", workspace_id: company.id, party, created_at: now,
    body: { source: opts.source ?? "camera", kind: opts.kind ?? "goods", written_at: indiaDate(now) },
    summary: `${n} page${n === 1 ? "" : "s"}`,
  };
  const target: PhotoTarget = { kind: "purchase_bill", id: billId, workspace_id: company.id, party, label: "Supplier bill" };
  // One millisecond apart, so the pages keep their order (oldest first) on the server.
  const photos = pages.map((p, i) => ({
    ...photoItemFor([create], target, { id: p.id, file_name: p.file_name, size: p.size, width: p.width, height: p.height }, now + 1 + i),
    summary: `Page ${i + 1} of ${n}`,
  }));
  const read: OutboxItem = {
    id: readItemId(billId), type: "purchase_read", workspace_id: company.id, party, created_at: now + 1 + n,
    body: { bill_id: billId }, after: billId, summary: "Read the bill",
  };
  return [create, ...photos, read];
}

/**
 * Add a scanned bill to the outbox, all or nothing: throws (saving nothing) when a page does not
 * fit in the phone's photo room. The same bill saved twice is kept once.
 */
export function withPurchaseScan(d: OutboxData, items: OutboxItem[]): OutboxData {
  const bill = items.find((x) => x.type === "purchase_bill");
  if (!bill) throw new Error("Nothing to save.");
  if (d.outbox.some((x) => x.id === bill.id)) return d;
  let next: OutboxData = { ...d, outbox: [...d.outbox, bill] };
  for (const it of items) if (it.type === "photo") next = withPhoto(next, it);
  for (const it of items) if (it.type === "purchase_read") next = { ...next, outbox: [...next.outbox, it] };
  return next;
}

/** Supplier bills waiting on the phone, with how many of their pages still wait. */
export function purchasesWaiting(items: OutboxItem[]): { id: string; workspace_id: string; created_at: number; pages: number; refused: boolean }[] {
  const ids = new Set<string>();
  for (const x of items) {
    if (x.type === "purchase_bill") ids.add(x.id);
    else if (x.type === "purchase_read") ids.add(String(x.body.bill_id ?? ""));
    else if (x.type === "photo" && photoBody(x).target_kind === "purchase_bill") ids.add(photoBody(x).target_id);
  }
  return [...ids].map((id) => {
    const mine = items.filter((x) => x.id === id || (x.type === "purchase_read" && x.body.bill_id === id) || (x.type === "photo" && photoBody(x).target_id === id));
    return {
      id,
      workspace_id: mine[0]!.workspace_id,
      created_at: Math.min(...mine.map((x) => x.created_at)),
      pages: mine.filter((x) => x.type === "photo").length,
      refused: mine.some((x) => !!x.error),
    };
  });
}

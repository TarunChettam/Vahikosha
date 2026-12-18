// Photos taken with no signal (Phase 5d): for an offline order, return request or visit. The photo
// is shrunk and saved again as JPEG on the phone (offline photos use the same rules as online,
// see shell/pages/attachments/image.ts), which leaves EXIF and GPS behind: the location never
// travels with a photo. Its bytes are kept encrypted on the phone (store.ts) and its outbox item
// carries only what the server needs to file it.
//
// The rules:
// - The photo's ID is made on the phone and is the file's ID on the server, so sending it twice
//   stores one file (POST /attachments is idempotent on id).
// - While the thing it belongs to still waits in the outbox, the photo follows that item (`after`)
//   and is sent only once the server has accepted it. While that item is refused, it waits with it.
// - At most 5 MB per photo and about 100 MB of offline photos on one phone; when full, the person
//   is told plainly and nothing already saved is touched.
// - A refused photo stays, with the server's reason, until the person tries again or removes it.
// Kept free of React and IndexedDB so it can be tested.

import { groupByCompany, type Draft } from "../shell/pages/sales/logic";
import { formatBytes } from "../shell/pages/attachments/image";
import { uploadHeaders, uploadPath } from "../shell/pages/attachments/logic";
import { indiaDate, OutboxData, OutboxItem } from "./outbox";

export const PHOTO_MAX_BYTES = 5 * 1024 * 1024;
export const PHOTOS_TOTAL_MAX_BYTES = 100 * 1024 * 1024;
export const PHOTO_MIME = "image/jpeg";
/** A photo may take a while on a weak signal; the server keeps one file per ID if it was slow. */
export const PHOTO_TIMEOUT_MS = 5 * 60_000;

export type PhotoTargetKind = "sales_doc" | "visit" | "purchase_bill";

/** What a photo is for, as the screen and the server need it. */
export type PhotoTarget = {
  kind: PhotoTargetKind;
  /** The thing's ID: the phone-made ID it was (or will be) created with. */
  id: string;
  /** The business it is filed in (a sales document: the company of its first party with lines). */
  workspace_id: string;
  party: { id: string; name: string };
  /** "Order", "Return request", "Visit", "Supplier bill". */
  label: string;
};

export type PhotoBody = {
  target_kind: PhotoTargetKind;
  target_id: string;
  file_name: string;
  caption: string | null;
  mime: string;
  size_bytes: number;
  width: number | null;
  height: number | null;
  written_at: string;
};

export const isPhoto = (x: Pick<OutboxItem, "type">) => x.type === "photo";
export const photoBody = (x: OutboxItem): PhotoBody => x.body as unknown as PhotoBody;

/** Bytes of offline photos kept on the phone (waiting or refused: both take room). */
export function photoBytes(items: OutboxItem[]): number {
  return items.filter(isPhoto).reduce((t, x) => t + (Number(photoBody(x).size_bytes) || 0), 0);
}

/** Can a photo of this size be kept? null when it can, else the words to show. */
export function photoRoomProblem(items: OutboxItem[], size: number): string | null {
  if (!(size > 0)) return "The photo is empty. Take it again.";
  if (size > PHOTO_MAX_BYTES) return `Even after shrinking, this photo is larger than ${formatBytes(PHOTO_MAX_BYTES)}. A photo must be ${formatBytes(PHOTO_MAX_BYTES)} or smaller.`;
  const used = photoBytes(items);
  if (used + size > PHOTOS_TOTAL_MAX_BYTES) {
    return `Photo storage on this phone is full (${formatBytes(used)} of ${formatBytes(PHOTOS_TOTAL_MAX_BYTES)} waiting to be sent). Nothing was lost: this photo was not saved. Send the waiting photos when you have signal, or remove some under "Waiting to be sent", then take it again.`;
  }
  return null;
}

/** The item a photo for this thing follows: the thing's own create item, while it waits. */
export function createItemOf(items: OutboxItem[], targetId: string): OutboxItem | null {
  return items.find((x) => x.id === targetId && (x.type === "sales_doc" || x.type === "visit" || x.type === "purchase_bill")) ?? null;
}

/** The outbox item for a photo. The day it was taken is its `written_at`. */
export function photoItemFor(
  items: OutboxItem[],
  t: PhotoTarget,
  photo: { id: string; file_name: string; caption?: string | null; size: number; width: number | null; height: number | null },
  now: number,
): OutboxItem {
  const after = createItemOf(items, t.id);
  const body: PhotoBody = {
    target_kind: t.kind, target_id: t.id, file_name: photo.file_name, caption: photo.caption?.trim() || null, mime: PHOTO_MIME,
    size_bytes: photo.size, width: photo.width, height: photo.height, written_at: indiaDate(now),
  };
  return {
    id: photo.id, type: "photo", workspace_id: t.workspace_id, party: t.party, created_at: after ? Math.max(now, after.created_at + 1) : now,
    body: body as unknown as Record<string, unknown>, after: after?.id, summary: `Photo for ${t.label.toLowerCase()}`,
  };
}

/** Add a photo item, refusing (with the words to show) when it does not fit. Run inside the
 *  store's one-at-a-time update, so the room is counted at the moment it is saved. */
export function withPhoto(d: OutboxData, item: OutboxItem): OutboxData {
  if (d.outbox.some((x) => x.id === item.id)) return d; // the same photo, saved once
  const problem = photoRoomProblem(d.outbox, photoBody(item).size_bytes);
  if (problem) throw new Error(problem);
  return { ...d, outbox: [...d.outbox, item] };
}

/** POST /attachments for a photo item: the file goes as the raw body; the name and caption go in
 *  headers (photoHeaders), never in the URL. */
export function photoPath(it: OutboxItem): string {
  const b = photoBody(it);
  return uploadPath(it.workspace_id, b.target_kind, b.target_id, { clientId: it.id, offline: true, writtenAt: b.written_at });
}

/** The photo's name and caption as percent-encoded headers. */
export function photoHeaders(it: OutboxItem): Record<string, string> {
  const b = photoBody(it);
  return uploadHeaders(b.file_name, b.caption);
}

/** Does the thing this photo belongs to still wait in the outbox (not on the server yet)? */
export function targetStillWaiting(items: OutboxItem[], it: OutboxItem): boolean {
  return isPhoto(it) && !!createItemOf(items, photoBody(it).target_id);
}

/** Photos waiting for a thing, oldest first. */
export function photosFor(items: OutboxItem[], targetId: string): OutboxItem[] {
  return items.filter((x) => isPhoto(x) && photoBody(x).target_id === targetId).sort((a, b) => a.created_at - b.created_at);
}

/** A sales document fixed under a new ID (the old one was already used on the server): its
 *  photos follow the new one, and the old item goes. Nothing else changes. */
export function withReplacedDoc(d: OutboxData, oldId: string, item: OutboxItem): OutboxData {
  const outbox = d.outbox
    .filter((x) => x.id !== oldId && x.id !== item.id)
    .map((x) => (isPhoto(x) && photoBody(x).target_id === oldId ? { ...x, after: item.id, body: { ...x.body, target_id: item.id } } : x));
  return { ...d, outbox: [...outbox, item] };
}

/** The target for an offline sales document in the outbox. The server files the photo in a
 *  company where the document has a part: the company of its first party with products (the
 *  same one the outbox shows). */
export function salesTarget(it: OutboxItem): PhotoTarget | null {
  if (it.type !== "sales_doc") return null;
  const d = it.draft as Pick<Draft, "lines" | "parties"> | undefined;
  let ws = it.workspace_id;
  if (d?.lines && d.parties) {
    const all = groupByCompany(d, it.workspace_id);
    const first = all.find((p) => p.party && p.lines.some((l) => l.product)) ?? all.find((p) => p.party);
    if (first) ws = first.company_id;
  }
  return { kind: "sales_doc", id: it.id, workspace_id: ws, party: it.party, label: it.kind === "return" ? "Return request" : "Order" };
}

/** The target for a visit (made on this phone, or the server's from the pack). */
export function visitTarget(v: { id: string; workspace_id: string; party: { id: string; name: string } }): PhotoTarget {
  return { kind: "visit", id: v.id, workspace_id: v.workspace_id, party: v.party, label: "Visit" };
}

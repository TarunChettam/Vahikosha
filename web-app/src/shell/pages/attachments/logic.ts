// Rules for files on a thing (money entry, sales document, dispatch, visit, party, Tally voucher),
// kept out of the screens so they can be tested: paths, what the person may do, plain messages.
//
// Tarun's answers, binding here: files stay in Vahikosha and never go into Tally; a removed file
// is never deleted, only hidden and kept with who, when and why; only Owner, Admin and Accountant
// (attachments.delete) remove files and see removed ones. The server decides all of this; the
// screen only shows what the listing's can_add / can_remove allow.

import type { BridgeError } from "../../../bridge/types";
import { DEFAULT_LIMITS, formatBytes, kindOf, type Limits } from "./image";

export type TargetKind = "money_entry" | "sales_doc" | "dispatch" | "visit" | "tally_voucher" | "party" | "purchase_bill";

export type Who = { id: string; name: string | null };

export type Attachment = {
  id: string; target_kind: TargetKind; target_id: string; file_name: string; mime: string; size_bytes: number;
  width: number | null; height: number | null; caption: string | null; status: "active" | "removed";
  /** Null when this person may not see when it was added (visits hide times from most people). */
  created_at: number | null; created_by: Who; removed_at: number | null; removed_by: Who | null; remove_reason: string | null;
  /** Null when visit times are hidden from this person. */
  offline: boolean | null; written_at: string | null; url: string;
  /** May this person remove this file (attachments.delete; with Own scope, only files they added). */
  can_remove?: boolean;
};

/** A resend of a file that someone else removed meanwhile: the server answers only this. */
export type RemovedResend = { id: string; target_kind: TargetKind; target_id: string; status: "removed" };

export type Listing = {
  attachments: Attachment[]; active_count: number; can_add: boolean; can_remove: boolean; max_files: number; limits: Limits;
};

export const MAX_CAPTION = 200;
export const MAX_REASON = 500;

const enc = encodeURIComponent;

/** GET path for the files of one thing. */
export function listPath(ws: string, kind: TargetKind, id: string, includeRemoved: boolean): string {
  return `/w/${enc(ws)}/attachments?target_kind=${kind}&target_id=${enc(id)}${includeRemoved ? "&include_removed=1" : ""}`;
}

/** POST path for one file: where it goes and its device-made ID. The name and caption go in
 *  headers (uploadHeaders), never in the URL, so they stay out of logs. */
export function uploadPath(ws: string, kind: TargetKind, id: string, p: { clientId: string; offline?: boolean; writtenAt?: string | null }): string {
  const q = new URLSearchParams({ target_kind: kind, target_id: id, id: p.clientId });
  if (p.offline) q.set("offline", "1");
  if (p.writtenAt) q.set("written_at", p.writtenAt);
  return `/w/${enc(ws)}/attachments?${q}`;
}

export const FILE_NAME_HEADER = "X-Vk-File-Name";
export const CAPTION_HEADER = "X-Vk-Caption";

/** The file name and caption as headers, percent-encoded UTF-8; both left out when empty. */
export function uploadHeaders(fileName?: string | null, caption?: string | null): Record<string, string> {
  const h: Record<string, string> = {};
  const n = fileName?.trim();
  const c = caption?.trim();
  if (n) h[FILE_NAME_HEADER] = encodeURIComponent(n);
  if (c) h[CAPTION_HEADER] = encodeURIComponent(c);
  return h;
}

/** Did the upload answer "already removed by someone else" (a resend)? It counts as done. */
export function isRemovedResend(v: unknown): v is RemovedResend {
  const o = v as Partial<Attachment> | null;
  return !!o && o.status === "removed" && typeof o.id === "string" && o.file_name === undefined;
}

/** May this person remove this one file? The row's own flag; older answers had only the list's. */
export function rowCanRemove(a: Attachment, l: Listing | null): boolean {
  if (a.status !== "active") return false;
  return a.can_remove ?? !!l?.can_remove;
}

export function removePath(ws: string, id: string): string {
  return `/w/${enc(ws)}/attachments/${enc(id)}/remove`;
}

/** The listing's `url` is a full /api/v1/... path; the bridge adds /api/v1 itself. */
export function apiPathOf(url: string, ws: string, id: string): string {
  const m = /^\/api\/v1(\/.*)$/.exec(url);
  return m ? m[1]! : `/w/${enc(ws)}/attachments/${enc(id)}/file`;
}

export const isImage = (a: { mime: string }) => kindOf(a.mime) === "image";
export const isPdf = (a: { mime: string }) => kindOf(a.mime) === "pdf";

/** Limits from the listing, or the server's usual ones until it loads. */
export function limitsOf(l: Listing | null): Limits {
  return { ...DEFAULT_LIMITS, ...(l?.limits ?? {}), max_files: l?.limits?.max_files ?? l?.max_files ?? DEFAULT_LIMITS.max_files };
}

/** Active files (not removed), in the order they were added. */
export function activeOf(l: Listing | null): Attachment[] {
  return (l?.attachments ?? []).filter((a) => a.status === "active");
}

/**
 * Why "Add" is not offered or is turned off right now, or null when it can be used. `hidden` means
 * the person may never add here (no button at all); otherwise the reason is shown beside it.
 */
export function addState(l: Listing | null, online: boolean): { hidden: boolean; reason: string | null } {
  if (!l || !l.can_add) return { hidden: true, reason: null };
  if (!online) return { hidden: false, reason: "No connection. Files can be added when Vahikosha is reachable again." };
  const max = limitsOf(l).max_files;
  if (l.active_count >= max) return { hidden: false, reason: `This has ${max} files, the most allowed. Remove one before adding another.` };
  return { hidden: false, reason: null };
}

/** "Photo · 830 KB" or "PDF · 2.4 MB". */
export function fileFacts(a: Pick<Attachment, "mime" | "size_bytes" | "width" | "height">): string {
  const k = kindOf(a.mime);
  const what = k === "pdf" ? "PDF" : k === "image" ? "Photo" : "File";
  return [what, formatBytes(a.size_bytes), a.width && a.height ? `${a.width} × ${a.height}` : null].filter(Boolean).join(" · ");
}

/** Server messages start in lower case ("a photo must be 5 MB or smaller"); screens use sentences. */
export function sentence(m: string): string {
  const t = m.trim();
  if (!t) return t;
  const s = t[0]!.toUpperCase() + t.slice(1);
  return /[.!?]$/.test(s) ? s : `${s}.`;
}

/** A failed call, in plain words for this screen. */
export function explain(err: unknown, doing: "load" | "add" | "remove" | "open"): string {
  const e = err as Partial<BridgeError> & { message?: string };
  if (e?.code === "network") {
    return doing === "add"
      ? "Not sent: Vahikosha cannot be reached. Check the connection and press Try again; the same file is sent once."
      : "Vahikosha cannot be reached. Check the connection and try again.";
  }
  if (e?.code === "not_signed_in") return "Please sign in again.";
  if (e?.code === "not_your_file") return "You can remove only files you added. The Owner, an Admin or an Accountant can remove others.";
  if (e?.code === "too_large" || e?.status === 413) return "This file is too large to send. A photo must be 5 MB or smaller and a PDF 10 MB or smaller.";
  if (e?.status === 409 && doing === "open") return PREPARING;
  if (e?.status === 403) {
    return doing === "remove" ? "Your role cannot remove files. The Owner, an Admin or an Accountant can."
      : doing === "add" ? "Your role cannot add files here." : "Your role does not show files here.";
  }
  if (e?.status === 404) return doing === "open" ? "This file is no longer available to you." : "This was not found, or your role cannot see it.";
  if (e?.status === 409 && doing === "remove") return "This file was already removed. The list shows the latest.";
  if (e?.status === 409 && doing === "add") return "This file was already sent differently. Close this and choose the file again.";
  return sentence(e?.message || "Something went wrong. Try again.");
}

export const PREPARING = "This photo is still being prepared. Try again in a minute.";

/** Whether a fetch of a file failed only because the server is still cleaning it. */
export function isPreparing(err: unknown): boolean {
  return (err as Partial<BridgeError>)?.status === 409;
}

/** Whether a load error means "your role does not show files here" rather than a failure to retry. */
export function isDenied(err: unknown): boolean {
  const e = err as Partial<BridgeError>;
  return e?.status === 403;
}

/** "Removed by Asha on 11 Dec 2026, 4:05 pm: wrong bill". */
export function removedText(a: Attachment, when: (ms: number) => string): string {
  const by = a.removed_by?.name ? ` by ${a.removed_by.name}` : "";
  const at = a.removed_at ? ` on ${when(a.removed_at)}` : "";
  return `Removed${by}${at}${a.remove_reason ? `: ${a.remove_reason}` : ""}`;
}

/** "Added by Ravi, 11 Dec 2026, 4:05 pm · taken offline on 10 Dec". Times only when shown. */
export function addedText(a: Attachment, when: (ms: number) => string, day: (iso: string) => string): string {
  const parts = [`Added by ${a.created_by.name ?? "someone"}`];
  if (a.created_at) parts[0] += `, ${when(a.created_at)}`;
  if (a.offline) parts.push(a.written_at ? `taken offline on ${day(a.written_at)}` : "taken offline");
  return parts.join(" · ");
}

/** "3 files" for a badge; null for none or unknown (no attachments.view). */
export function countLabel(n: number | null | undefined, noun: "file" | "photo" = "file"): string | null {
  if (!n || n < 0) return null;
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

/**
 * How an upload went, from the answer: a new file; the same bytes already on this thing (the
 * server returns the existing row, with its own caption); or a file removed meanwhile.
 * `clientId` is the ID this device sent; `firstSentAt` when it first tried (a retry of our own
 * lost answer keeps the same ID and was created after that).
 */
export function addOutcome(answer: Attachment | RemovedResend, clientId: string, firstSentAt: number): "attached" | "already_attached" | "removed" {
  if (isRemovedResend(answer)) return "removed";
  if (answer.id !== clientId) return "already_attached";
  if (answer.created_at != null && answer.created_at < firstSentAt - 5_000) return "already_attached";
  return "attached";
}

/**
 * Where focus goes after a file is removed from the viewer: the same tile if it is still listed
 * (Show removed is on), else the next one, else the one before, else null (the Add button).
 */
export function focusAfterRemove(before: string[], removed: string, after: string[]): string | null {
  const now = new Set(after);
  if (now.has(removed)) return removed;
  const i = before.indexOf(removed);
  for (let j = i + 1; j < before.length; j++) if (now.has(before[j]!)) return before[j]!;
  for (let j = i - 1; j >= 0; j--) if (now.has(before[j]!)) return before[j]!;
  return after[0] ?? null;
}

/** The next file in the viewer, round the photos only, for the arrow keys. */
export function stepImage(list: Attachment[], currentId: string, by: 1 | -1): string | null {
  const imgs = list.filter(isImage);
  const i = imgs.findIndex((a) => a.id === currentId);
  if (i < 0 || imgs.length < 2) return null;
  return imgs[(i + by + imgs.length) % imgs.length]!.id;
}

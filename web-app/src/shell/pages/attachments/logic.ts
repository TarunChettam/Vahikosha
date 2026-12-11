// Rules for files on a thing (money entry, sales document, dispatch, visit, party, Tally voucher),
// kept out of the screens so they can be tested: paths, what the person may do, plain messages.
//
// Tarun's answers, binding here: files stay in Vahikosha and never go into Tally; a removed file
// is never deleted, only hidden and kept with who, when and why; only Owner, Admin and Accountant
// (attachments.delete) remove files and see removed ones. The server decides all of this; the
// screen only shows what the listing's can_add / can_remove allow.

import type { BridgeError } from "../../../bridge/types";
import { DEFAULT_LIMITS, formatBytes, kindOf, type Limits } from "./image";

export type TargetKind = "money_entry" | "sales_doc" | "dispatch" | "visit" | "tally_voucher" | "party";

export type Who = { id: string; name: string | null };

export type Attachment = {
  id: string; target_kind: TargetKind; target_id: string; file_name: string; mime: string; size_bytes: number;
  width: number | null; height: number | null; caption: string | null; status: "active" | "removed";
  /** Null when this person may not see when it was added (visits hide times from most people). */
  created_at: number | null; created_by: Who; removed_at: number | null; removed_by: Who | null; remove_reason: string | null;
  offline: boolean; written_at: string | null; url: string;
};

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

/** POST path for one file: everything but the bytes goes in the query string. */
export function uploadPath(ws: string, kind: TargetKind, id: string, p: { clientId: string; fileName: string; caption?: string | null; offline?: boolean; writtenAt?: string | null }): string {
  const q = new URLSearchParams({ target_kind: kind, target_id: id, id: p.clientId, file_name: p.fileName });
  const caption = p.caption?.trim();
  if (caption) q.set("caption", caption);
  if (p.offline) q.set("offline", "1");
  if (p.writtenAt) q.set("written_at", p.writtenAt);
  return `/w/${enc(ws)}/attachments?${q}`;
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
  if (e?.status === 403) {
    return doing === "remove" ? "Your role cannot remove files. The Owner, an Admin or an Accountant can."
      : doing === "add" ? "Your role cannot add files here." : "Your role does not show files here.";
  }
  if (e?.status === 404) return doing === "open" ? "This file is no longer available to you." : "This was not found, or your role cannot see it.";
  if (e?.status === 413) return "This file is too large to send. A photo must be 5 MB or smaller and a PDF 10 MB or smaller.";
  if (e?.status === 409 && doing === "remove") return "This file was already removed. The list shows the latest.";
  if (e?.status === 409 && doing === "add") return "This file was already sent differently. Close this and choose the file again.";
  return sentence(e?.message || "Something went wrong. Try again.");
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

/** The next file in the viewer, round the photos only, for the arrow keys. */
export function stepImage(list: Attachment[], currentId: string, by: 1 | -1): string | null {
  const imgs = list.filter(isImage);
  const i = imgs.findIndex((a) => a.id === currentId);
  if (i < 0 || imgs.length < 2) return null;
  return imgs[(i + by + imgs.length) % imgs.length]!.id;
}

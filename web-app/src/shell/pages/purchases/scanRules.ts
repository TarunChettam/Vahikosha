// Rules for scanning a bill, kept apart from the screen so they can be tested: which files can be
// a page, putting pages in order, and what is sent (online) or kept on the phone (offline).

import { DEFAULT_LIMITS, formatBytes, kindOf, MAX_SOURCE_IMAGE_BYTES } from "../attachments/image";

/** The server takes up to 20 pages a bill. */
export const MAX_PAGES = 20;

/** Can this file be a page? null when it can, else the words to show. */
export function pageProblem(f: { type: string; name: string; size: number }, have: number, photosOnly: boolean): string | null {
  if (have >= MAX_PAGES) return `a bill can have up to ${MAX_PAGES} pages.`;
  if (f.size <= 0) return "the file is empty.";
  const k = kindOf(f.type, f.name);
  if (k === "pdf" && photosOnly) return "with no connection only photos can be kept. Add the PDF when you are online.";
  if (k === "other") return "choose a photo (JPEG, PNG or WebP) or a PDF.";
  if (k === "pdf" && f.size > DEFAULT_LIMITS.pdf_bytes) return `a PDF must be ${formatBytes(DEFAULT_LIMITS.pdf_bytes)} or smaller.`;
  if (k === "image" && f.size > MAX_SOURCE_IMAGE_BYTES) return "this photo is too large to open. Take it again.";
  return null;
}

/** Move one page earlier (-1) or later (+1); the list is unchanged at either end. */
export function movePage<T>(pages: T[], index: number, by: -1 | 1): T[] {
  const to = index + by;
  if (index < 0 || index >= pages.length || to < 0 || to >= pages.length) return pages;
  const out = [...pages];
  [out[index], out[to]] = [out[to]!, out[index]!];
  return out;
}

/** "camera" when any page came from the phone's camera, else "upload". */
export function sourceOf(pages: { from: "camera" | "upload" }[]): "camera" | "upload" {
  return pages.some((p) => p.from === "camera") ? "camera" : "upload";
}

/** Why these pages cannot be kept on the phone (a PDF needs a connection), or null. */
export function offlineProblem(pages: { prepared: { mime: string } }[]): string | null {
  if (!pages.length) return "Add at least one page.";
  if (pages.some((p) => kindOf(p.prepared.mime) !== "image")) return "With no connection only photos can be kept on this phone. Remove the PDF, or send it when you are online.";
  return null;
}

/** Where the online send got to, so "Try again" carries on from there with the same IDs. */
export type Progress = { created: boolean; sent: string[]; read: boolean };
export const NO_PROGRESS: Progress = { created: false, sent: [], read: false };

/** The next step of an online send. */
export function nextStep(p: Progress, pageIds: string[]): { step: "create" } | { step: "page"; id: string; n: number } | { step: "read" } | { step: "done" } {
  if (!p.created) return { step: "create" };
  const i = pageIds.findIndex((id) => !p.sent.includes(id));
  if (i >= 0) return { step: "page", id: pageIds[i]!, n: i + 1 };
  if (!p.read) return { step: "read" };
  return { step: "done" };
}

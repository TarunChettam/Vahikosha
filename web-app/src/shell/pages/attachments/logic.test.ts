import { describe, expect, it } from "vitest";
import { BridgeError } from "../../../bridge/types";
import {
  PREPARING, activeOf, addOutcome, addState, focusAfterRemove, addedText, apiPathOf, countLabel, explain, fileFacts, isDenied, isPreparing, isRemovedResend, limitsOf, listPath, removePath,
  removedText, rowCanRemove, sentence, stepImage, uploadHeaders, uploadPath, type Attachment, type Listing,
} from "./logic";
import { ObjectUrls } from "./urls";

const att = (id: string, over: Partial<Attachment> = {}): Attachment => ({
  id, target_kind: "money_entry", target_id: "e1", file_name: `${id}.jpg`, mime: "image/jpeg", size_bytes: 1000, width: 800, height: 600,
  caption: null, status: "active", created_at: 1765440000000, created_by: { id: "u1", name: "Ravi" }, removed_at: null, removed_by: null,
  remove_reason: null, offline: false, written_at: null, url: `/api/v1/w/ws1/attachments/${id}/file`, ...over,
});
const listing = (over: Partial<Listing> = {}): Listing => ({
  attachments: [], active_count: 0, can_add: true, can_remove: false, max_files: 20,
  limits: { image_bytes: 5242880, pdf_bytes: 10485760, mimes: ["image/jpeg", "image/png", "image/webp", "application/pdf"], max_files: 20 }, ...over,
});

describe("paths", () => {
  it("lists one thing's files, with removed ones only when asked", () => {
    expect(listPath("ws1", "sales_doc", "d1", false)).toBe("/w/ws1/attachments?target_kind=sales_doc&target_id=d1");
    expect(listPath("ws1", "visit", "v1", true)).toBe("/w/ws1/attachments?target_kind=visit&target_id=v1&include_removed=1");
  });
  it("keeps only where the file goes and its device-made ID in the URL", () => {
    const p = uploadPath("ws1", "tally_voucher", "guid-1:2", { clientId: "abc12345-x" });
    const q = new URL(p, "http://x").searchParams;
    expect(p.startsWith("/w/ws1/attachments?")).toBe(true);
    expect(Object.fromEntries(q)).toEqual({ target_kind: "tally_voucher", target_id: "guid-1:2", id: "abc12345-x" });
  });
  it("sends the name and caption as percent-encoded headers, never in the URL", () => {
    expect(uploadHeaders("Bill अ copy.pdf", "  front & back  ")).toEqual({ "X-Vk-File-Name": "Bill%20%E0%A4%85%20copy.pdf", "X-Vk-Caption": "front%20%26%20back" });
    expect(uploadHeaders("p.jpg", " ")).toEqual({ "X-Vk-File-Name": "p.jpg" });
    expect(uploadHeaders(null, null)).toEqual({});
    expect(decodeURIComponent(uploadHeaders("नमस्ते.jpg")["X-Vk-File-Name"]!)).toBe("नमस्ते.jpg");
  });
  it("marks offline photos with their day", () => {
    const q = new URL(uploadPath("ws1", "visit", "v1", { clientId: "abcdefgh", offline: true, writtenAt: "2026-12-10" }), "http://x").searchParams;
    expect([...q.keys()].sort()).toEqual(["id", "offline", "target_id", "target_kind", "written_at"]);
    expect(q.get("offline")).toBe("1");
    expect(q.get("written_at")).toBe("2026-12-10");
  });
  it("turns the listing's file URL into a bridge path, and builds one if it is odd", () => {
    expect(apiPathOf("/api/v1/w/ws1/attachments/a1/file", "ws1", "a1")).toBe("/w/ws1/attachments/a1/file");
    expect(apiPathOf("https://elsewhere/x", "ws1", "a1")).toBe("/w/ws1/attachments/a1/file");
    expect(removePath("ws1", "a1")).toBe("/w/ws1/attachments/a1/remove");
  });
});

describe("what the person may do", () => {
  it("shows no Add button at all to someone the server does not allow", () => {
    expect(addState(listing({ can_add: false }), true)).toEqual({ hidden: true, reason: null });
    expect(addState(null, true).hidden).toBe(true);
  });
  it("turns Add off with a reason while offline or at 20 files", () => {
    expect(addState(listing(), false).reason).toMatch(/No connection/);
    expect(addState(listing({ active_count: 20 }), true).reason).toMatch(/20 files, the most allowed/);
    expect(addState(listing({ active_count: 19 }), true)).toEqual({ hidden: false, reason: null });
  });
  it("uses the server's limits, or the usual ones before it loads", () => {
    expect(limitsOf(null).max_files).toBe(20);
    expect(limitsOf(listing({ limits: { image_bytes: 1, pdf_bytes: 2, mimes: [], max_files: 5 } })).max_files).toBe(5);
  });
  it("offers Remove per file from the row's own flag (Own scope: only my files)", () => {
    const l = listing({ can_remove: true });
    expect(rowCanRemove(att("mine", { can_remove: true }), l)).toBe(true);
    expect(rowCanRemove(att("theirs", { can_remove: false }), l)).toBe(false);
    expect(rowCanRemove(att("old"), l)).toBe(true); // an older answer without the row flag
    expect(rowCanRemove(att("old"), listing())).toBe(false);
    expect(rowCanRemove(att("gone", { status: "removed", can_remove: true }), l)).toBe(false);
  });
  it("keeps removed files out of the active list", () => {
    const l = listing({ attachments: [att("a"), att("b", { status: "removed" })] });
    expect(activeOf(l).map((a) => a.id)).toEqual(["a"]);
  });
});

describe("messages", () => {
  it("explains a dropped connection on add as safe to retry", () => {
    expect(explain(new BridgeError("network", "x"), "add")).toMatch(/Try again; the same file is sent once/);
  });
  it("names who may remove files when a remove is refused", () => {
    expect(explain(new BridgeError("forbidden", "forbidden", 403), "remove")).toMatch(/Owner, an Admin or an Accountant/);
  });
  it("explains someone else's file, a too large file and a photo still being cleaned", () => {
    expect(explain(new BridgeError("not_your_file", "you may remove only files you added", 403), "remove")).toMatch(/only files you added/);
    expect(explain(new BridgeError("too_large", "the file is too large", 413), "add")).toMatch(/5 MB or smaller and a PDF 10 MB/);
    expect(explain(new BridgeError("conflict", "waiting", 409), "open")).toBe(PREPARING);
    expect(PREPARING).toBe("This photo is still being prepared. Try again in a minute.");
    expect(isPreparing(new BridgeError("conflict", "x", 409))).toBe(true);
  });
  it("treats the short answer for a file removed meanwhile as done, not as a new file", () => {
    expect(isRemovedResend({ id: "a1", target_kind: "visit", target_id: "v1", status: "removed" })).toBe(true);
    expect(isRemovedResend(att("a1", { status: "removed" }))).toBe(false);
    expect(isRemovedResend(att("a1"))).toBe(false);
    expect(isRemovedResend(null)).toBe(false);
  });
  it("tells permission apart from failure on load", () => {
    expect(isDenied(new BridgeError("forbidden", "x", 403))).toBe(true);
    expect(isDenied(new BridgeError("network", "x"))).toBe(false);
    expect(explain(new BridgeError("not_found", "x", 404), "open")).toMatch(/no longer available/);
  });
  it("turns the server's lower-case messages into sentences", () => {
    expect(explain(new BridgeError("bad_request", "a photo must be 5 MB or smaller", 400), "add")).toBe("A photo must be 5 MB or smaller.");
    expect(sentence("done.")).toBe("Done.");
  });
  it("says who removed a file, when and why", () => {
    const a = att("a", { status: "removed", removed_by: { id: "u2", name: "Asha" }, removed_at: 1, remove_reason: "wrong bill" });
    expect(removedText(a, () => "11 Dec")).toBe("Removed by Asha on 11 Dec: wrong bill");
  });
  it("never shows 'null' when a visit's times, offline mark and day are hidden", () => {
    const a = att("a", { created_at: null, offline: null, written_at: null });
    expect(addedText(a, () => "T", (d) => d)).toBe("Added by Ravi");
    expect(addedText(att("b", { created_at: null, offline: null, written_at: null, created_by: { id: "u", name: null } }), () => "T", (d) => d)).toBe("Added by someone");
  });
  it("leaves out the time when the server hides it, and notes offline photos", () => {
    const a = att("a", { created_at: null, offline: true, written_at: "2026-12-10" });
    expect(addedText(a, () => "T", (d) => d)).toBe("Added by Ravi · taken offline on 2026-12-10");
    expect(addedText(att("b"), () => "T", (d) => d)).toBe("Added by Ravi, T");
  });
  it("describes a file in a few words and counts files for badges", () => {
    expect(fileFacts(att("a"))).toBe("Photo · 1000 bytes · 800 × 600");
    expect(fileFacts({ mime: "application/pdf", size_bytes: 2 * 1024 * 1024, width: null, height: null })).toBe("PDF · 2 MB");
    expect(countLabel(0)).toBeNull();
    expect(countLabel(null)).toBeNull();
    expect(countLabel(1)).toBe("1 file");
    expect(countLabel(3, "photo")).toBe("3 photos");
  });
});

describe("after an upload", () => {
  const T = 1765440000000;
  it("calls it attached when the server stored our file (also after a retry of a lost answer)", () => {
    expect(addOutcome(att("c1", { created_at: T + 100 }), "c1", T)).toBe("attached");
    expect(addOutcome(att("c1", { created_at: null }), "c1", T)).toBe("attached"); // visit times hidden
  });
  it("says already attached when the same bytes were there before (another ID, or older than our first try)", () => {
    expect(addOutcome(att("old1", { created_at: T - 86_400_000 }), "c1", T)).toBe("already_attached");
    expect(addOutcome(att("old1", { created_at: null }), "c1", T)).toBe("already_attached");
    expect(addOutcome(att("c1", { created_at: T - 60_000 }), "c1", T)).toBe("already_attached");
  });
  it("says removed for the short answer of a file removed meanwhile", () => {
    expect(addOutcome({ id: "c1", target_kind: "party", target_id: "p", status: "removed" }, "c1", T)).toBe("removed");
  });
});

describe("focus after a remove", () => {
  it("goes to the next tile, else the one before, else the Add button", () => {
    expect(focusAfterRemove(["a", "b", "c"], "b", ["a", "c"])).toBe("c");
    expect(focusAfterRemove(["a", "b", "c"], "c", ["a", "b"])).toBe("b");
    expect(focusAfterRemove(["a"], "a", [])).toBeNull();
  });
  it("stays on the same tile while removed files are shown", () => {
    expect(focusAfterRemove(["a", "b"], "a", ["a", "b"])).toBe("a");
  });
});

describe("viewer steps", () => {
  it("goes round the photos only, skipping PDFs", () => {
    const list = [att("a"), att("p", { mime: "application/pdf" }), att("b"), att("c")];
    expect(stepImage(list, "a", 1)).toBe("b");
    expect(stepImage(list, "a", -1)).toBe("c");
    expect(stepImage(list, "c", 1)).toBe("a");
    expect(stepImage([att("a")], "a", 1)).toBeNull();
  });
});

describe("object URLs", () => {
  function maker() {
    const made: string[] = [];
    const revoked: string[] = [];
    let n = 0;
    return { made, revoked, m: { create: () => { const u = `blob:${++n}`; made.push(u); return u; }, revoke: (u: string) => void revoked.push(u) } };
  }
  it("fetches each file once and gives every URL back when the screen closes", async () => {
    const k = maker();
    const urls = new ObjectUrls(k.m);
    let loads = 0;
    const load = async () => (loads++, new Blob(["x"]));
    const [a1, a2] = await Promise.all([urls.get("a", load), urls.get("a", load)]);
    expect(a1).toBe(a2);
    expect(loads).toBe(1);
    await urls.get("b", load);
    urls.close();
    expect(k.revoked.sort()).toEqual(k.made.sort());
    expect(urls.size).toBe(0);
  });
  it("gives back URLs of files no longer listed", async () => {
    const k = maker();
    const urls = new ObjectUrls(k.m);
    const ua = await urls.get("a", async () => new Blob(["a"]));
    await urls.get("b", async () => new Blob(["b"]));
    urls.keepOnly(["b"]);
    expect(k.revoked).toEqual([ua]);
    expect(urls.peek("a")).toBeUndefined();
  });
  it("never makes a URL for a fetch that finishes after the screen closed", async () => {
    const k = maker();
    const urls = new ObjectUrls(k.m);
    let finish!: (b: Blob) => void;
    const p = urls.get("a", () => new Promise<Blob>((ok) => (finish = ok)));
    urls.close();
    finish(new Blob(["late"]));
    await expect(p).rejects.toThrow();
    expect(k.made).toEqual([]);
  });
  it("tries again after a failed fetch", async () => {
    const urls = new ObjectUrls(maker().m);
    await expect(urls.get("a", async () => Promise.reject(new Error("net")))).rejects.toThrow("net");
    await expect(urls.get("a", async () => new Blob(["ok"]))).resolves.toMatch(/^blob:/);
  });
});

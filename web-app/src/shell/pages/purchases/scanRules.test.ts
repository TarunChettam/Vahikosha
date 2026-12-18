import { describe, expect, it } from "vitest";
import { MAX_PAGES, movePage, nextStep, NO_PROGRESS, offlineProblem, pageProblem, sourceOf } from "./scanRules";
import { keyProblem, settingsBody } from "./settingsRules";
import type { Settings } from "./types";

describe("pages of a bill", () => {
  it("takes photos and PDFs, and only photos with no connection", () => {
    const jpg = { type: "image/jpeg", name: "p1.jpg", size: 2_000_000 };
    const pdf = { type: "application/pdf", name: "bill.pdf", size: 500_000 };
    expect(pageProblem(jpg, 0, false)).toBeNull();
    expect(pageProblem(pdf, 0, false)).toBeNull();
    expect(pageProblem(pdf, 0, true)).toMatch(/only photos/);
    expect(pageProblem({ type: "text/plain", name: "a.txt", size: 10 }, 0, false)).toMatch(/photo .* or a PDF/);
    expect(pageProblem({ ...pdf, size: 11 * 1024 * 1024 }, 0, false)).toMatch(/10 MB/);
    expect(pageProblem({ ...jpg, size: 0 }, 0, false)).toMatch(/empty/);
    expect(pageProblem(jpg, MAX_PAGES, false)).toMatch(/20 pages/);
  });
  it("moves a page earlier or later, and not past either end", () => {
    expect(movePage(["a", "b", "c"], 1, -1)).toEqual(["b", "a", "c"]);
    expect(movePage(["a", "b", "c"], 1, 1)).toEqual(["a", "c", "b"]);
    const same = ["a", "b"];
    expect(movePage(same, 0, -1)).toBe(same);
    expect(movePage(same, 1, 1)).toBe(same);
  });
  it("says camera when any page was taken with the camera", () => {
    expect(sourceOf([{ from: "upload" }, { from: "camera" }])).toBe("camera");
    expect(sourceOf([{ from: "upload" }])).toBe("upload");
  });
  it("keeps only photos on the phone", () => {
    expect(offlineProblem([])).toMatch(/at least one/);
    expect(offlineProblem([{ prepared: { mime: "image/jpeg" } }])).toBeNull();
    expect(offlineProblem([{ prepared: { mime: "image/jpeg" } }, { prepared: { mime: "application/pdf" } }])).toMatch(/only photos/);
  });
  it("carries on an online send from where it stopped: bill, each page in order, then read", () => {
    const ids = ["p1", "p2"];
    expect(nextStep(NO_PROGRESS, ids)).toEqual({ step: "create" });
    expect(nextStep({ created: true, sent: [], read: false }, ids)).toEqual({ step: "page", id: "p1", n: 1 });
    expect(nextStep({ created: true, sent: ["p1"], read: false }, ids)).toEqual({ step: "page", id: "p2", n: 2 });
    expect(nextStep({ created: true, sent: ["p1", "p2"], read: false }, ids)).toEqual({ step: "read" });
    expect(nextStep({ created: true, sent: ["p1", "p2"], read: true }, ids)).toEqual({ step: "done" });
  });
});

describe("the Owner's settings", () => {
  const d: Settings = {
    reading_enabled: true, reading_available: true, model: "claude-opus-5-5", key_set: true, key_last4: "1234", can_change: true,
    default_godowns: [{ workspace_id: "ws1", company: "Sharma Traders", godown: "Main", godowns: ["Main", "Back"] }, { workspace_id: "ws2", company: "Sharma Agencies", godown: null, godowns: [] }],
  };
  const form = { reading_enabled: true, model: "claude-opus-5-5", key: "", clear_key: false, godowns: { ws1: "Main", ws2: "" } };
  it("sends nothing when nothing changed", () => {
    expect(settingsBody(d, form)).toBeNull();
  });
  it("sends only what changed; the key only when one is typed", () => {
    expect(settingsBody(d, { ...form, godowns: { ws1: "Back", ws2: "" } })).toEqual({ default_godowns: [{ workspace_id: "ws1", godown: "Back" }] });
    expect(settingsBody(d, { ...form, godowns: { ws1: "", ws2: "" } })).toEqual({ default_godowns: [{ workspace_id: "ws1", godown: null }] });
    expect(settingsBody(d, { ...form, key: "  sk-new-key-0000000000000000  " })).toEqual({ api_key: "sk-new-key-0000000000000000" });
    expect(settingsBody(d, { ...form, model: " claude-other " })).toEqual({ model: "claude-other" });
    expect(settingsBody(d, { ...form, reading_enabled: false })).toEqual({ reading_enabled: false });
  });
  it("clearing the key turns reading off with it", () => {
    expect(settingsBody(d, { ...form, clear_key: true, reading_enabled: false })).toEqual({ clear_key: true });
    expect(settingsBody({ ...d, key_set: false, reading_enabled: false }, { ...form, reading_enabled: true, key: "sk-0123456789abcdefghijkl" })).toEqual({ api_key: "sk-0123456789abcdefghijkl", reading_enabled: true });
  });
  it("checks the key looks like one before sending", () => {
    expect(keyProblem("")).toBeNull();
    expect(keyProblem("short")).toMatch(/does not look/);
    expect(keyProblem("has a space in it 0123456789")).toMatch(/does not look/);
    expect(keyProblem("sk-ant-0123456789abcdefghij")).toBeNull();
  });
});

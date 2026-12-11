import { describe, expect, it } from "vitest";
import { ownEvent } from "./kit";

// A tiny stand-in for elements: each knows the dialog it sits in.
const el = (dialog: object | null) => ({ closest: (s: string) => (s === "dialog" ? dialog : null) });

describe("Dialog events", () => {
  it("takes Escape (cancel), close and keys from its own dialog and the controls in it", () => {
    const parent = { name: "parent" };
    expect(ownEvent({ target: parent as never, currentTarget: parent as never })).toBe(true);
    expect(ownEvent({ target: el(parent) as never, currentTarget: parent as never })).toBe(true);
  });
  it("ignores events from a dialog opened inside it, in the DOM or through a portal", () => {
    const parent = { name: "parent" };
    const child = { name: "child", ...el(null) };
    // The child dialog's own cancel/close: React passes it up to the parent's handlers.
    expect(ownEvent({ target: child as never, currentTarget: parent as never })).toBe(false);
    // A button inside the child dialog.
    expect(ownEvent({ target: el(child) as never, currentTarget: parent as never })).toBe(false);
    expect(ownEvent({ target: null, currentTarget: parent as never })).toBe(false);
  });
});

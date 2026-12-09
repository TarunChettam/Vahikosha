import { describe, expect, it } from "vitest";
import { createSignal, packDue, startOfflineSync } from "./sync";

const flush = () => new Promise((ok) => setTimeout(ok, 0));
const noTimers = { set: () => 0, clear: () => undefined };

describe("offline work reaches the server as soon as the copy is unlocked", () => {
  it("saves the packs the moment sign-in unlocks the copy, not on the next timer", async () => {
    let open = false;
    const signal = createSignal<string>();
    const calls: string[] = [];
    const stop = startOfflineSync({
      unlocked: async () => open, onUnlock: (f) => signal.on(f), timers: noTimers,
      send: async () => void calls.push("send"), refresh: async () => void calls.push("refresh"), check: async () => void calls.push("check"),
    });
    await flush();
    expect(calls).toEqual(["check"]); // still locked: nothing sent, nothing fetched
    open = true;
    signal.emit("sunil");
    await flush();
    expect(calls).toEqual(["check", "send", "refresh", "check"]);
    stop();
    signal.emit("sunil");
    await flush();
    expect(calls).toHaveLength(4);
  });

  it("keeps going when a step fails", async () => {
    const calls: string[] = [];
    startOfflineSync({
      unlocked: async () => true, onUnlock: () => () => undefined, timers: noTimers,
      send: async () => Promise.reject(new Error("no signal")), refresh: async () => void calls.push("refresh"),
    });
    await flush();
    expect(calls).toEqual(["refresh"]);
  });

  it("fetches a pack when there is none, it is another company's, or it is old", () => {
    expect(packDue(null, "w", 0, 10)).toBe(true);
    expect(packDue({ workspace_id: "x", made_at: 0 }, "w", 0, 10)).toBe(true);
    expect(packDue({ workspace_id: "w", made_at: 0 }, "w", 11, 10)).toBe(true);
    expect(packDue({ workspace_id: "w", made_at: 0 }, "w", 5, 10)).toBe(false);
  });
});

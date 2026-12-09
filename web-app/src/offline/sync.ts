// When the phone talks to the server about offline work: at once when a signed-in screen opens,
// again the moment the offline copy is unlocked (the key is made from the password a second or
// two after sign-in), and then on timers. Kept free of React and IndexedDB so it can be tested.

/** A tiny event: listeners added with `on` are called by `emit`. */
export function createSignal<T = void>() {
  const listeners = new Set<(v: T) => void>();
  return {
    on(f: (v: T) => void): () => void {
      listeners.add(f);
      return () => void listeners.delete(f);
    },
    emit(v: T) {
      for (const f of [...listeners]) f(v);
    },
  };
}

export type SyncDeps = {
  /** Is the offline copy open for the person signed in now? */
  unlocked: () => Promise<boolean>;
  /** Subscribe to "the offline copy was just unlocked". */
  onUnlock: (f: () => void) => () => void;
  /** Send the outbox. */
  send: () => Promise<unknown>;
  /** Save fresh packs (parties, products, prices) on the phone. */
  refresh: () => Promise<unknown>;
  /** Count what waits and what was refused, for the screen. */
  check?: () => Promise<unknown>;
  sendEveryMs?: number;
  refreshEveryMs?: number;
  timers?: { set: (f: () => void, ms: number) => unknown; clear: (t: unknown) => void };
};

/** Start the loop; returns the function that stops it. A failure never stops it. */
export function startOfflineSync(d: SyncDeps): () => void {
  const timers = d.timers ?? { set: (f, ms) => setInterval(f, ms), clear: (t) => clearInterval(t as ReturnType<typeof setInterval>) };
  let live = true;
  const quiet = (p: () => Promise<unknown>) => p().catch(() => undefined);
  const guarded = (p: () => Promise<unknown>) => async () => {
    if (live && (await d.unlocked())) await p();
  };
  const send = guarded(d.send);
  const refresh = guarded(d.refresh);
  const check = async () => {
    if (live && d.check) await d.check();
  };
  const tick = async () => {
    await quiet(send);
    await quiet(refresh);
    await quiet(check);
  };
  const first = tick();
  const off = d.onUnlock(() => void tick());
  const t1 = timers.set(() => void quiet(send).then(() => quiet(check)), d.sendEveryMs ?? 20_000);
  const t2 = timers.set(() => void quiet(refresh), d.refreshEveryMs ?? 10 * 60_000);
  void first;
  return () => {
    live = false;
    off();
    timers.clear(t1);
    timers.clear(t2);
  };
}

/** Should the pack be fetched again: none yet, another company, or older than `maxAgeMs`? */
export function packDue(cur: { workspace_id: string; made_at: number } | null | undefined, workspaceId: string, now: number, maxAgeMs: number): boolean {
  return !cur || cur.workspace_id !== workspaceId || now - cur.made_at > maxAgeMs;
}

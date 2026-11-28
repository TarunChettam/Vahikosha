import type { Bridge } from "./types";
import { tauriBridge } from "./tauri";

export * from "./types";

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

let bridge: Bridge = tauriBridge;
if (!inTauri && import.meta.env.DEV) {
  // Browser preview during development only. Never part of a release build.
  bridge = (await import("./dev")).devBridge;
}

export { bridge };

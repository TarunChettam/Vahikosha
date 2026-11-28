import { invoke } from "@tauri-apps/api/core";
import { Bridge, BridgeError } from "./types";

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    const err = e as { code?: string; message?: string };
    throw new BridgeError(err?.code ?? "error", err?.message ?? String(e));
  }
}

export const tauriBridge: Bridge = {
  kind: "desktop",
  status: () => call("status"),
  probe: (endpoint) => call("probe", { endpoint }),
  runSetup: (req) => call("run_setup", { req }),
  pairDevice: (endpoint, code, deviceName) => call("pair_device", { endpoint, code, deviceName }),
  signIn: (loginId, password, appCode) => call("sign_in", { loginId, password, appCode }),
  signOut: () => call("sign_out"),
  api: (method, path, body) => call("api", { method, path, body: body ?? null }),
  forgetServer: () => call("forget_server"),
};

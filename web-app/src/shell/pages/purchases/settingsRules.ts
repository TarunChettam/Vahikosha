// What the Owner's settings form sends: only what changed. The key is sent only when a new one is
// typed, and is never kept anywhere but the form's box until then.

import type { Settings } from "./types";

export const DEFAULT_MODEL = "claude-opus-5-5";

export type SettingsForm = { reading_enabled: boolean; model: string; key: string; clear_key: boolean; godowns: Record<string, string> };

/** The server takes 20 to 300 printable characters with no spaces. */
export function keyProblem(key: string): string | null {
  const k = key.trim();
  if (!k) return null;
  if (k.length < 20 || k.length > 300 || !/^[\x21-\x7e]+$/.test(k)) return "This does not look like a key. Paste it again, without spaces.";
  return null;
}

/** The PUT body, or null when nothing changed. */
export function settingsBody(d: Settings, f: SettingsForm): Record<string, unknown> | null {
  const out: Record<string, unknown> = {};
  const key = f.key.trim();
  if (f.clear_key && d.key_set) out.clear_key = true;
  else if (key) out.api_key = key;
  const enabled = f.clear_key ? false : f.reading_enabled;
  if (enabled !== d.reading_enabled && !(out.clear_key && !enabled)) out.reading_enabled = enabled;
  const model = f.model.trim();
  if (model && model !== d.model) out.model = model;
  const godowns = d.default_godowns
    .filter((g) => (f.godowns[g.workspace_id] ?? "").trim() !== (g.godown ?? ""))
    .map((g) => ({ workspace_id: g.workspace_id, godown: (f.godowns[g.workspace_id] ?? "").trim() || null }));
  if (godowns.length) out.default_godowns = godowns;
  return Object.keys(out).length ? out : null;
}

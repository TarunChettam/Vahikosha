import { createContext, useContext } from "react";

export type Me = {
  user: { id: string; login_id: string; display_name: string; email: string | null; mobile: string | null; app_code_enabled: boolean; must_change_password: boolean };
  device_id: string;
  workspaces: { id: string; name: string; role_code: string; role_name: string; organisation_id?: string }[];
};

export type Perm = { module: string; action: string; scope: "own" | "branch" | "workspace" };

export type Session = {
  me: Me;
  workspaceId: string;
  workspace: Me["workspaces"][number];
  perms: Perm[];
  can: (module: string, action?: string) => boolean;
  /** How far a permission reaches, or null when the person does not have it. */
  scope: (module: string, action?: string) => Perm["scope"] | null;
  /** Path under the current workspace, e.g. ws("/members") -> /w/<id>/members */
  ws: (path: string) => string;
  refreshMe: () => Promise<void>;
  /** The party open on the Parties page, if any. */
  partyId: string | null;
  /** Open one party's page (null goes back to the list). */
  openParty: (id: string | null) => void;
  /** The product open on the Inventory page, if any. */
  productId: string | null;
  /** Open one product's page (null goes back to the catalogue). */
  openProduct: (id: string | null) => void;
  /** Go to another section, optionally to one of its tabs. */
  go: (section: import("./nav").SectionId, tab?: string) => void;
  /** The tab asked for by the last go(), if any. */
  tab: string | null;
  /** Switch to another business and open a section there (and a party or product in it). */
  openCompany: (workspaceId: string, section: import("./nav").SectionId, open?: { party?: string; product?: string }) => void;
  /** Businesses of the same organisation as the current one (two or more show "All companies"). */
  sameOrg: Me["workspaces"];
  /** The Owner's setting (Business profile): show all chosen companies together in one window
   *  (parties, outstanding, Dashboard, new entries ask for the company), or each separately. */
  together: boolean;
  /** The companies chosen for "together" (the ones that count in All companies). */
  groupCompanies: { id: string; name: string }[];
  /** Read the setting again after it changed. */
  reloadGroup: () => void;
  signOut: () => void;
};

export const SessionContext = createContext<Session | null>(null);

export function useSession(): Session {
  const s = useContext(SessionContext);
  if (!s) throw new Error("useSession outside the signed-in shell");
  return s;
}

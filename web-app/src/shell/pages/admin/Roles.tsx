import { useEffect, useMemo, useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Badge, Banner, Button, Card, Loading } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { Role } from "./types";

type Catalogue = { modules: { module: string; actions: string[] }[]; scopes: string[] };

const MODULE_LABEL: Record<string, string> = {
  dashboard: "Dashboard", parties: "Parties", receivables: "Payments & receivables", sales: "Sales & orders", inventory: "Inventory", prices: "Prices", costs: "Cost & stock value",
  dispatch: "Dispatch", attachments: "Attachments", routes: "Routes & collections", service: "Service", communication: "Communication", reports: "Reports",
  tally: "Tally", users: "Users", roles: "Roles", devices: "Devices", workspace: "Businesses", branches: "Branches", audit: "Audit log",
  business: "Business profile", data: "Data & backups", licence: "Licence",
};
const ACTIONS = ["view", "create", "edit", "delete", "approve", "assign", "export", "print", "manage"];
const SCOPE_LABEL: Record<string, string> = { "": "—", own: "Own", branch: "Branch", workspace: "All" };

export function Roles() {
  const s = useSession();
  const roles = useLoad<{ roles: Role[] }>(s.ws("/roles"));
  const cat = useLoad<Catalogue>(s.ws("/permission-catalogue"));
  const [sel, setSel] = useState<string | null>(null);
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ tone: "success" | "danger" | "warning"; text: string } | null>(null);

  const role = roles.data?.roles.find((r) => r.id === sel) ?? roles.data?.roles[0];
  const original = useMemo(() => Object.fromEntries((role?.permissions ?? []).map((p) => [`${p.module}:${p.action}`, p.scope])), [role]);
  useEffect(() => {
    setDraft(original);
    setMsg(null);
  }, [original]);

  const locked = !role || role.code === "owner" || role.code === "support" || !s.can("roles", "manage");
  const changed = JSON.stringify(Object.entries(draft).filter(([, v]) => v).sort()) !== JSON.stringify(Object.entries(original).sort());

  async function save() {
    if (!role) return;
    setBusy(true);
    setMsg(null);
    try {
      const permissions = Object.entries(draft)
        .filter(([, scope]) => scope)
        .map(([k, scope]) => {
          const [module, action] = k.split(":");
          return { module, action, scope };
        });
      await bridge.api("PUT", s.ws(`/roles/${role.id}/permissions`), { version: role.version, permissions });
      setMsg({ tone: "success", text: `${role.name} saved. People with this role get the change the next time they sign in.` });
      await roles.reload();
    } catch (err) {
      const be = err as BridgeError;
      setMsg(be.code === "conflict" ? { tone: "warning", text: "Someone else changed this role meanwhile. The latest version is shown." } : { tone: "danger", text: be.message });
      await roles.reload();
    } finally {
      setBusy(false);
    }
  }

  if (roles.error || cat.error) return <Banner tone="danger">{roles.error ?? cat.error}</Banner>;
  if (!roles.data || !cat.data || !role) return <Loading />;

  return (
    <div className="split">
      <Card>
        <div className="list-select" role="group" aria-label="Roles">
          {roles.data.roles.map((r) => (
            <button key={r.id} type="button" aria-pressed={r.id === role.id} onClick={() => setSel(r.id)}>
              <span>{r.name}</span>
              <span className="cell-sub">{r.permissions.length} permissions</span>
            </button>
          ))}
        </div>
      </Card>
      <Card
        title={role.name}
        actions={!locked ? <Button variant="primary" busy={busy} disabled={!changed} onClick={save}>Save role</Button> : <Badge>{role.code === "owner" ? "Owner can do everything" : role.code === "support" ? "Set by Vahikosha" : "View only"}</Badge>}
      >
        {role.description ? <p className="muted" style={{ marginBottom: 12 }}>{role.description}</p> : null}
        {msg ? <div style={{ marginBottom: 12 }}><Banner tone={msg.tone}>{msg.text}</Banner></div> : null}
        <p className="cell-sub" style={{ marginBottom: 8 }}>For each action: Own = only their own records, Branch = their branches, All = the whole business.</p>
        <div className="table-wrap">
          <table className="table perm-matrix">
            <thead>
              <tr>
                <th scope="col">Section</th>
                {ACTIONS.map((a) => <th key={a} scope="col">{a}</th>)}
              </tr>
            </thead>
            <tbody>
              {cat.data.modules.map((m) => (
                <tr key={m.module}>
                  <th scope="row" style={{ textTransform: "none", position: "static", background: "transparent", fontWeight: 500, color: "inherit", fontSize: 14, letterSpacing: 0 }}>{MODULE_LABEL[m.module] ?? m.module}</th>
                  {ACTIONS.map((a) => {
                    if (!m.actions.includes(a)) return <td key={a} className="perm-na" aria-label="not applicable">·</td>;
                    const k = `${m.module}:${a}`;
                    const v = draft[k] ?? "";
                    return (
                      <td key={a}>
                        {locked ? (
                          v ? <Badge tone="info">{SCOPE_LABEL[v]}</Badge> : <span className="perm-na">—</span>
                        ) : (
                          <select aria-label={`${MODULE_LABEL[m.module] ?? m.module}: ${a}`} value={v} onChange={(e) => setDraft({ ...draft, [k]: e.target.value })}>
                            <option value="">—</option>
                            {cat.data!.scopes.map((sc) => <option key={sc} value={sc}>{SCOPE_LABEL[sc]}</option>)}
                          </select>
                        )}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Card>
    </div>
  );
}

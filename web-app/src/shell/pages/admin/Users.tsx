import { FormEvent, useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Badge, Banner, Button, Dialog, EmptyState, Field, Loading, PasswordInput, Select, TextInput } from "../../../ui/kit";
import { loginIdError, passwordError } from "../../../validate";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { Member, Role } from "./types";

export function Users() {
  const s = useSession();
  const members = useLoad<{ members: Member[] }>(s.ws("/members"));
  const roles = useLoad<{ roles: Role[] }>(s.can("roles") ? s.ws("/roles") : null);
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<Member | null>(null);
  const [msg, setMsg] = useState<string | null>(null);

  if (members.error) return <Banner tone="danger">{members.error}</Banner>;
  if (!members.data) return <Loading />;
  const list = members.data.members;

  return (
    <div className="form">
      <div className="toolbar">
        <p className="muted">{list.filter((m) => m.status === "active").length} active people in {s.workspace.name}</p>
        {s.can("users", "create") ? <Button variant="primary" icon="add" onClick={() => setAdding(true)}>Add person</Button> : null}
      </div>
      {msg ? <Banner tone="success">{msg}</Banner> : null}
      {list.length === 0 ? (
        <EmptyState icon="users" title="No people yet" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr><th>Name</th><th>User ID</th><th>Role</th><th>App code</th><th>Status</th><th className="actions"><span className="sr-only">Actions</span></th></tr>
            </thead>
            <tbody>
              {list.map((m) => (
                <tr key={m.member_id}>
                  <td><div className="cell-main">{m.display_name}</div>{m.email ? <div className="cell-sub">{m.email}</div> : null}</td>
                  <td className="mono">{m.login_id}</td>
                  <td>{m.role_name}</td>
                  <td>{m.app_code_enabled ? <Badge tone="success">On</Badge> : ["owner", "administrator"].includes(m.role_code) ? <Badge tone="warning">Not set up</Badge> : <span className="muted">—</span>}</td>
                  <td>{m.status !== "active" ? <Badge>Removed</Badge> : m.sign_in_blocked ? <Badge tone="danger">Access revoked</Badge> : <Badge tone="success">Active</Badge>}</td>
                  <td className="actions">
                    {s.can("users", "edit") && m.role_code !== "owner" && m.user_id !== s.me.user.id ? (
                      <Button size="sm" variant="ghost" icon="edit" onClick={() => setEditing(m)}>Change</Button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <AddPerson open={adding} roles={roles.data?.roles ?? []} onClose={() => setAdding(false)} onAdded={(name) => { setAdding(false); setMsg(`${name} was added. Give them their user ID and temporary password, and a pairing code for their device.`); void members.reload(); }} />
      {editing ? <EditPerson member={editing} roles={roles.data?.roles ?? []} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); void members.reload(); }} /> : null}
    </div>
  );
}

function assignable(roles: Role[], myRole: string) {
  // Only the Owner can make Administrators; nobody can create another Owner or Vahikosha Support here.
  return roles.filter((r) => r.code !== "owner" && r.code !== "support" && (myRole === "owner" || r.code !== "administrator"));
}

function AddPerson({ open, roles, onClose, onAdded }: { open: boolean; roles: Role[]; onClose: () => void; onAdded: (name: string) => void }) {
  const s = useSession();
  const [f, setF] = useState({ login_id: "", display_name: "", temporary_password: "", role_code: "salesperson", email: "", mobile: "" });
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const options = assignable(roles, s.workspace.role_code);

  async function submit(e: FormEvent) {
    e.preventDefault();
    const errs = {
      display_name: f.display_name.trim() ? null : "Enter their name.",
      login_id: loginIdError(f.login_id),
      temporary_password: passwordError(f.temporary_password),
    };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws("/members"), {
        login_id: f.login_id.trim().toLowerCase(),
        display_name: f.display_name.trim(),
        temporary_password: f.temporary_password,
        role_code: f.role_code,
        email: f.email.trim() || null,
        mobile: f.mobile.trim() || null,
      });
      onAdded(f.display_name.trim());
      setF({ login_id: "", display_name: "", temporary_password: "", role_code: "salesperson", email: "", mobile: "" });
    } catch (err) {
      const be = err as BridgeError;
      setError(be.code === "conflict" ? "That user ID is already taken." : be.message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open={open} title="Add a person" onClose={onClose} footer={<><Button onClick={onClose}>Cancel</Button><Button variant="primary" type="submit" form="add-person" busy={busy}>Add person</Button></>}>
      <form id="add-person" className="form" onSubmit={submit} noValidate>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <Field label="Name" required error={errors.display_name}>
          {(p) => <TextInput {...p} value={f.display_name} onChange={(e) => setF({ ...f, display_name: e.target.value })} autoFocus />}
        </Field>
        <div className="form-row">
          <Field label="User ID" required error={errors.login_id}>
            {(p) => <TextInput {...p} value={f.login_id} onChange={(e) => setF({ ...f, login_id: e.target.value })} spellCheck={false} autoComplete="off" />}
          </Field>
          <Field label="Role">
            {(p) => (
              <Select {...p} value={f.role_code} onChange={(e) => setF({ ...f, role_code: e.target.value })}>
                {options.map((r) => <option key={r.code} value={r.code}>{r.name}</option>)}
              </Select>
            )}
          </Field>
        </div>
        <Field label="Temporary password" required error={errors.temporary_password} hint="They must choose their own password the first time they sign in.">
          {(p) => <PasswordInput {...p} value={f.temporary_password} onChange={(e) => setF({ ...f, temporary_password: e.target.value })} autoComplete="new-password" />}
        </Field>
        <div className="form-row">
          <Field label="Email" hint="Optional.">
            {(p) => <TextInput {...p} type="email" value={f.email} onChange={(e) => setF({ ...f, email: e.target.value })} />}
          </Field>
          <Field label="Mobile" hint="Optional.">
            {(p) => <TextInput {...p} type="tel" value={f.mobile} onChange={(e) => setF({ ...f, mobile: e.target.value })} />}
          </Field>
        </div>
      </form>
    </Dialog>
  );
}

function EditPerson({ member, roles, onClose, onSaved }: { member: Member; roles: Role[]; onClose: () => void; onSaved: () => void }) {
  const s = useSession();
  const [role, setRole] = useState(member.role_code);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [confirm, setConfirm] = useState<"revoke" | "delete" | null>(null);
  const isOwner = s.workspace.role_code === "owner";

  async function act(action: "revoke" | "restore" | "delete") {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws(`/members/${member.member_id}/${action}`), { version: member.version });
      onSaved();
    } catch (err) {
      const be = err as BridgeError;
      setError(be.code === "conflict" ? "Someone else changed this person meanwhile. Close and open again." : be.message);
    } finally {
      setBusy(false);
    }
  }

  async function save(body: Record<string, unknown>) {
    setBusy(true);
    setError(null);
    try {
      await bridge.api("PATCH", s.ws(`/members/${member.member_id}`), { version: member.version, ...body });
      onSaved();
    } catch (err) {
      const be = err as BridgeError;
      setError(be.code === "conflict" ? "Someone else changed this person meanwhile. Close and open again." : be.message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open
      title={member.display_name}
      onClose={onClose}
      footer={
        member.status === "active" ? (
          <>
            {s.can("users", "delete") ? <Button variant="danger" icon="delete" onClick={() => setConfirmRemove(true)} disabled={busy}>Remove from business</Button> : null}
            {s.can("users", "delete") && isOwner ? (
              member.sign_in_blocked
                ? <Button icon="approve" onClick={() => act("restore")} busy={busy}>Restore access</Button>
                : <Button variant="danger" icon="lock" onClick={() => setConfirm("revoke")} disabled={busy}>Revoke access</Button>
            ) : null}
            {s.can("users", "delete") ? <Button variant="danger" icon="delete" onClick={() => setConfirm("delete")} disabled={busy}>Delete person</Button> : null}
            <span style={{ flex: 1 }} />
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} disabled={role === member.role_code} onClick={() => save({ role_code: role })}>Save</Button>
          </>
        ) : (
          <>
            {s.can("users", "delete") ? <Button variant="danger" icon="delete" onClick={() => setConfirm("delete")} disabled={busy}>Delete person</Button> : null}
            <span style={{ flex: 1 }} />
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} onClick={() => save({ status: "active" })}>Add back</Button>
          </>
        )
      }
    >
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {confirmRemove ? (
        <Banner tone="warning" title={`Remove ${member.display_name}?`} action={<Button variant="danger" size="sm" busy={busy} onClick={() => save({ status: "removed" })}>Yes, remove</Button>}>
          They will be signed out everywhere and cannot sign in to this business. Their past work stays in the records.
        </Banner>
      ) : null}
      {confirm === "revoke" ? (
        <Banner tone="warning" title={`Revoke ${member.display_name}'s access?`} action={<Button variant="danger" size="sm" busy={busy} onClick={() => act("revoke")}>Yes, revoke</Button>}>
          They are signed out on every device at once and cannot sign in to any company. They stay on the list, and you can restore their access later.
        </Banner>
      ) : null}
      {confirm === "delete" ? (
        <Banner tone="warning" title={`Delete ${member.display_name}?`} action={<Button variant="danger" size="sm" busy={busy} onClick={() => act("delete")}>Yes, delete</Button>}>
          They are signed out, their devices are detached, and they are taken off the Users and Devices lists of this business. Their name stays on past entries and in the audit log. Adding the same user ID again brings them back.
        </Banner>
      ) : null}
      {member.sign_in_blocked ? <Banner tone="danger">Their access is revoked: they cannot sign in.</Banner> : null}
      {member.status === "active" ? (
        <Field label="Role" hint="A new role applies the next time they sign in.">
          {(p) => (
            <Select {...p} value={role} onChange={(e) => setRole(e.target.value)}>
              {assignable(roles, s.workspace.role_code).map((r) => <option key={r.code} value={r.code}>{r.name}</option>)}
            </Select>
          )}
        </Field>
      ) : (
        <p>{member.display_name} was removed from this business. You can add them back with their previous role.</p>
      )}
    </Dialog>
  );
}

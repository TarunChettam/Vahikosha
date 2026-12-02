import { FormEvent, useState } from "react";
import { bridge, BridgeError } from "../../../bridge";
import { Banner, Button, Dialog, EmptyState, Field, Loading, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";

type Branch = { id: string; code: string; name: string; address: string | null; state_code: string | null; status?: string };

export function Branches() {
  const s = useSession();
  const list = useLoad<{ branches: Branch[] }>(s.ws("/branches"));
  const [open, setOpen] = useState(false);
  const [f, setF] = useState({ code: "", name: "", address: "" });
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    const errs = { code: /^[A-Za-z0-9-]{1,20}$/.test(f.code.trim()) ? null : "Use 1 to 20 letters, digits or dashes, for example HO or BLR.", name: f.name.trim() ? null : "Enter the branch name." };
    setErrors(errs);
    if (Object.values(errs).some(Boolean)) return;
    setBusy(true);
    setError(null);
    try {
      await bridge.api("POST", s.ws("/branches"), { code: f.code.trim().toUpperCase(), name: f.name.trim(), address: f.address.trim() || null });
      setOpen(false);
      setF({ code: "", name: "", address: "" });
      await list.reload();
    } catch (err) {
      const be = err as BridgeError;
      setError(be.code === "conflict" ? "A branch with that code already exists." : be.message);
    } finally {
      setBusy(false);
    }
  }

  if (list.error) return <Banner tone="danger">{list.error}</Banner>;
  if (!list.data) return <Loading />;
  return (
    <div className="form">
      <div className="toolbar">
        <p className="muted">Branches limit what people with branch-level access can see.</p>
        {s.can("branches", "create") ? <Button variant="primary" icon="add" onClick={() => setOpen(true)}>Add branch</Button> : null}
      </div>
      {list.data.branches.length === 0 ? (
        <EmptyState icon="branch" title="No branches" />
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead><tr><th>Code</th><th>Name</th><th>Address</th></tr></thead>
            <tbody>
              {list.data.branches.map((b) => (
                <tr key={b.id}><td className="mono">{b.code}</td><td className="cell-main">{b.name}</td><td>{b.address ?? <span className="muted">—</span>}</td></tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <Dialog open={open} title="Add a branch" size="sm" onClose={() => setOpen(false)} footer={<><Button onClick={() => setOpen(false)}>Cancel</Button><Button variant="primary" type="submit" form="add-branch" busy={busy}>Add branch</Button></>}>
        <form id="add-branch" className="form" onSubmit={submit} noValidate>
          {error ? <Banner tone="danger">{error}</Banner> : null}
          <Field label="Short code" required error={errors.code}>
            {(p) => <TextInput {...p} className="input mono" value={f.code} maxLength={20} onChange={(e) => setF({ ...f, code: e.target.value.toUpperCase() })} autoFocus />}
          </Field>
          <Field label="Name" required error={errors.name}>
            {(p) => <TextInput {...p} value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} />}
          </Field>
          <Field label="Address" hint="Optional.">
            {(p) => <TextInput {...p} value={f.address} onChange={(e) => setF({ ...f, address: e.target.value })} />}
          </Field>
        </form>
      </Dialog>
    </div>
  );
}

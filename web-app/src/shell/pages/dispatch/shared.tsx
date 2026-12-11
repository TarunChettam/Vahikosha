// Small pieces the dispatch screens share: chips, the "could not load" banner that tells a
// missing permission apart from a failure, the connection note and a transporter picker.

import { useEffect, useState } from "react";
import { Badge, Banner, Button, Select } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { DS_STATUS, progressFor, tallyChip } from "./logic";
import type { DispatchProgress, DispatchStatus, TransporterList } from "./types";

export function DsStatusBadge({ status }: { status: DispatchStatus }) {
  const [label, tone] = DS_STATUS[status] ?? [status, "neutral"];
  return <Badge tone={tone}>{label}</Badge>;
}

/** Dispatch progress of an order, once it is confirmed (or closed after goods went out). */
export function DispatchProgressBadge({ p, status }: { p: DispatchProgress | null | undefined; status: string }) {
  const v = progressFor(p, status);
  return v ? <Badge tone={v[1]}>{v[0]}</Badge> : null;
}

/** "Tally invoice not made yet" until an accountant links the invoice; dispatch never writes to Tally. */
export function TallyInvoiceChip({ made, numbers }: { made: boolean; numbers?: string[] }) {
  const c = tallyChip(made, numbers);
  return <Badge tone={c.tone}>{c.label}</Badge>;
}

/** A load error: "your role cannot" for a 403, otherwise the message with Try again. */
export function LoadError({ what, error, onRetry }: { what: string; error: string; onRetry: () => void }) {
  const denied = /forbidden|not allowed|permission/i.test(error);
  return denied ? (
    <Banner tone="warning" title={`Your role cannot open ${what}`}>Ask your Owner if you need dispatch access in this company.</Banner>
  ) : (
    <Banner tone="danger" title={`Could not load ${what}`} action={<Button size="sm" icon="refresh" onClick={onRetry}>Try again</Button>}>{error}</Banner>
  );
}

/** Whether the browser says it has a connection. Dispatch has no offline copy: changes need the server. */
export function useOnline(): boolean {
  const [on, setOn] = useState(() => (typeof navigator === "undefined" ? true : navigator.onLine !== false));
  useEffect(() => {
    const up = () => setOn(true);
    const down = () => setOn(false);
    window.addEventListener("online", up);
    window.addEventListener("offline", down);
    return () => (window.removeEventListener("online", up), window.removeEventListener("offline", down));
  }, []);
  return on;
}

export function OfflineNote() {
  return <Banner tone="warning" title="No connection">Dispatch works only while Vahikosha is reachable. Nothing here is kept offline; try again when you are back.</Banner>;
}

/** The live transporters of one company (a dispatch takes a transporter of its own company). */
export function useTransporters(ws: string | null) {
  const s = useSession();
  return useLoad<TransporterList>(ws ? s.ws(`/dispatch/transporters?workspace_id=${encodeURIComponent(ws)}`) : null);
}

export function TransporterSelect({ id, ws, value, onChange }: { id: string; ws: string; value: string; onChange: (v: string) => void }) {
  const t = useTransporters(ws);
  const live = t.data?.transporters.filter((x) => !x.archived || x.id === value) ?? [];
  return (
    <>
      <Select id={id} value={value} onChange={(e) => onChange(e.target.value)} disabled={!t.data}>
        <option value="">{t.error ? "Could not load transporters" : !t.data ? "Loading…" : live.length ? "No transporter (own vehicle)" : "No transporters yet"}</option>
        {live.map((x) => <option key={x.id} value={x.id}>{x.name}{x.phone ? ` · ${x.phone}` : ""}</option>)}
      </Select>
    </>
  );
}

// The outcome sheet (after a check-in, or to change an outcome later) and the visit details
// dialog with its history and Cancel. Each keeps the visit as it was when it opened: a save sends
// only what changed, with that version, so it never overwrites someone else's change unseen.

import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Dialog, Field, Icon, TextInput, formatDateTime } from "../../../ui/kit";
import { useSession } from "../../session";
import { todayIso } from "../money/shared";
import { FarChip, LateChip, MapLink, OutcomeBadge, OutcomeChips, VisitTime } from "./shared";
import {
  LOCATION_TEXT, dmyIso, isClash, linkCount, outcomeFormOf, outcomePatch, outcomeProblems, visitHistoryText, whereText, type OutcomeForm,
} from "./logic";
import type { Outcome, Visit } from "./types";
import { Attachments } from "../attachments/Attachments";

export type SheetExtras = {
  /** Take an order or record a receipt for this visit's party (saves the outcome first). */
  onTakeOrder?: (v: Visit) => void;
  onReceipt?: (v: Visit) => void;
  /** Why order and receipt are not offered here (another company), with a way there. */
  elsewhere?: { company: string; onSwitch: () => void } | null;
};

export function OutcomeSheet({ visit, suggest, onClose, onSaved, extras }: {
  visit: Visit; suggest?: Outcome | ""; onClose: () => void; onSaved: (v: Visit) => void; extras?: SheetExtras;
}) {
  const s = useSession();
  // As it was when the sheet opened, the version above all.
  const [opened, setOpened] = useState(visit);
  const [initial, setInitial] = useState<OutcomeForm>(() => outcomeFormOf(visit));
  const [f, setF] = useState<OutcomeForm>(() => ({ ...outcomeFormOf(visit), outcome: suggest || visit.outcome || "" }));
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clash, setClash] = useState(false);
  const [tried, setTried] = useState(false);
  const today = todayIso();
  const problems = outcomeProblems(f, today);
  const bad = Object.keys(problems).length > 0;

  /** Save what changed; returns the saved visit, or null when it did not save. */
  async function save(): Promise<Visit | null> {
    setTried(true);
    if (bad) return null;
    const body = outcomePatch(initial, f, opened.version);
    if (!body) return opened;
    setError(null);
    try {
      const v = await bridge.api<Visit>("PATCH", s.ws(`/visits/${opened.id}`), body);
      onSaved(v);
      return v;
    } catch (e) {
      const m = (e as Error).message;
      setError(m);
      if (isClash(m)) setClash(true);
      return null;
    }
  }
  async function run(what: string, then?: (v: Visit) => void) {
    setBusy(what);
    const v = await save();
    setBusy(null);
    if (v) (then ? then(v) : onClose());
  }
  async function reopen() {
    setBusy("reopen");
    try {
      const v = await bridge.api<Visit>("GET", s.ws(`/visits/${opened.id}`));
      setOpened(v);
      setInitial(outcomeFormOf(v));
      setF(outcomeFormOf(v));
      setClash(false);
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  const orders = linkCount(opened.links, "order");
  const receipts = linkCount(opened.links, "money");
  return (
    <Dialog open title={`Visit: ${opened.party.name}`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Later</Button><Button variant="primary" busy={busy === "save"} disabled={clash || !!busy} onClick={() => void run("save")}>Save outcome</Button></>}>
      <div className="form">
        <p className="vs-loc-note">
          <Icon name="visit" size={16} />
          <span>Checked in at <VisitTime v={opened} /> · {whereText(opened)}</span>
        </p>
        {opened.far ? <div><FarChip v={opened} /> <span className="cell-sub">Shown only; the visit is saved.</span></div> : null}
        {opened.recorded_late ? <div><LateChip v={opened} /></div> : null}
        {clash ? (
          <Banner tone="warning" title="Someone else changed this visit" action={<Button size="sm" icon="refresh" busy={busy === "reopen"} onClick={() => void reopen()}>Show the latest</Button>}>
            Nothing was saved. Look at their change, then make yours again.
          </Banner>
        ) : error ? <Banner tone="danger" title="Not saved">{error}</Banner> : null}
        <OutcomeChips value={f.outcome} onChange={(o) => setF((x) => ({ ...x, outcome: o }))} />
        <Field label="Note" error={tried ? problems.note ?? null : null}>
          {(p) => <textarea {...p} className="input textarea" rows={3} maxLength={2000} value={f.note} onChange={(e) => setF((x) => ({ ...x, note: e.target.value }))} />}
        </Field>
        <Field label="Next visit" hint={f.outcome === "follow_up" ? "A follow-up for this date is made for the person who visited (once per visit)." : "Optional."} error={tried ? problems.next_visit_on ?? null : null}>
          {(p) => <TextInput {...p} type="date" min={today} value={f.next_visit_on} onChange={(e) => setF((x) => ({ ...x, next_visit_on: e.target.value }))} />}
        </Field>
        {opened.attachments_count !== null && opened.status !== "cancelled" ? (
          <Attachments kind="visit" targetId={opened.id} ws={opened.workspace_id} title="Photos" photosOnly
            emptyText="No photos yet. Add one of the shop, the display or the stock if it helps." />
        ) : null}
        {extras && (extras.onTakeOrder || extras.onReceipt || extras.elsewhere) ? (
          <div className="form">
            {orders || receipts ? (
              <p className="cell-sub">Linked to this visit: {[orders ? `${orders} order${orders === 1 ? "" : "s"}` : null, receipts ? `${receipts} receipt${receipts === 1 ? "" : "s"}` : null].filter(Boolean).join(", ")}</p>
            ) : null}
            {extras.elsewhere ? (
              <Banner tone="info" action={<Button size="sm" onClick={extras.elsewhere.onSwitch}>Open {extras.elsewhere.company}</Button>}>
                This party is in {extras.elsewhere.company}. Open it there to take an order or record a receipt.
              </Banner>
            ) : (
              <div className="vs-sheet-actions">
                {extras.onTakeOrder ? <Button icon="sales-order" busy={busy === "order"} disabled={clash || !!busy} onClick={() => void run("order", extras.onTakeOrder)}>Take order</Button> : null}
                {extras.onReceipt ? <Button icon="receipt" busy={busy === "receipt"} disabled={clash || !!busy} onClick={() => void run("receipt", extras.onReceipt)}>Record receipt</Button> : null}
              </div>
            )}
          </div>
        ) : null}
      </div>
    </Dialog>
  );
}

/** One visit: where, outcome, links and history; change the outcome or cancel it when allowed. */
export function VisitDialog({ id, onClose, onChanged }: { id: string; onClose: () => void; onChanged: (v: Visit) => void }) {
  const s = useSession();
  const [v, setV] = useState<Visit | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"view" | "outcome" | "cancel">("view");
  useEffect(() => {
    let live = true;
    setV(null);
    setError(null);
    bridge.api<Visit>("GET", s.ws(`/visits/${id}`)).then((x) => live && setV(x), (e) => live && setError((e as Error).message));
    return () => {
      live = false;
    };
  }, [id]); // eslint-disable-line react-hooks/exhaustive-deps
  const changed = (x: Visit) => (setV(x), onChanged(x), setMode("view"));
  if (v && mode === "outcome") return <OutcomeSheet visit={v} onClose={() => setMode("view")} onSaved={changed} />;
  if (v && mode === "cancel") return <CancelDialog v={v} onClose={() => setMode("view")} onDone={changed} />;
  return (
    <Dialog open title={v ? `Visit: ${v.party.name}` : "Visit"} onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>Close</Button>
          {v?.can.cancel ? <Button variant="danger" onClick={() => setMode("cancel")}>Cancel visit</Button> : null}
          {v?.can.edit ? <Button variant="primary" onClick={() => setMode("outcome")}>Change outcome</Button> : null}
        </>
      }>
      {error ? <Banner tone="danger" title="Could not open this visit">{/not found/i.test(error) ? "It does not exist or your role cannot see it." : error}</Banner> : !v ? <p className="muted">Opening…</p> : (
        <div className="form">
          {v.status === "cancelled" ? <Banner tone="warning" title="Cancelled">{v.cancel_reason ?? ""}{v.cancelled_by?.name ? ` (${v.cancelled_by.name})` : ""}</Banner> : null}
          <dl className="vs-facts">
            <dt>Company</dt><dd>{v.company.name ?? "—"}</dd>
            <dt>Who</dt><dd>{v.person.name ?? "—"}</dd>
            <dt>Checked in</dt><dd><VisitTime v={v} full />{v.offline ? ` · written offline${v.written_at ? ` on ${dmyIso(v.written_at)}` : ""}` : ""}</dd>
            {v.checked_out_at ? <><dt>Checked out</dt><dd>{formatDateTime(v.checked_out_at)}</dd></> : null}
            <dt>Location</dt><dd>{whereText(v)} {v.location ? <MapLink loc={v.location} label="Open map" /> : null}</dd>
            <dt>Outcome</dt><dd><span className="badge-stack"><OutcomeBadge o={v.outcome} /><FarChip v={v} /><LateChip v={v} /></span></dd>
            {v.note ? <><dt>Note</dt><dd className="pre-wrap">{v.note}</dd></> : null}
            {v.next_visit_on ? <><dt>Next visit</dt><dd>{dmyIso(v.next_visit_on)}</dd></> : null}
            {v.links.length ? <><dt>Linked</dt><dd>{v.links.map((l) => (l.kind === "order" ? "order" : l.kind === "money" ? "receipt" : "follow-up")).join(", ")}</dd></> : null}
          </dl>
          {v.location_status !== "ok" ? <p className="cell-sub">{LOCATION_TEXT[v.location_status]}: the visit was saved without a location.</p> : null}
          {v.attachments_count !== null ? (
            <Attachments kind="visit" targetId={v.id} ws={v.workspace_id} title="Photos" photosOnly
              onCount={(n) => { if (n !== (v.attachments_count ?? 0)) { const x = { ...v, attachments_count: n }; setV(x); onChanged(x); } }} />
          ) : null}
          {v.history?.length ? (
            <div>
              <h3 className="section-title">History</h3>
              <ul className="reason-list">
                {v.history.map((h, i) => <li key={i}><span className="cell-sub">{formatDateTime(h.at)}{h.by ? ` · ${h.by}` : ""}</span> {visitHistoryText(h.action, h.detail)}</li>)}
              </ul>
            </div>
          ) : null}
        </div>
      )}
    </Dialog>
  );
}

function CancelDialog({ v: live, onClose, onDone }: { v: Visit; onClose: () => void; onDone: (v: Visit) => void }) {
  const s = useSession();
  const [v] = useState(live);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function go() {
    setBusy(true);
    setError(null);
    try {
      onDone(await bridge.api<Visit>("POST", s.ws(`/visits/${v.id}/cancel`), { version: v.version, reason: reason.trim() }));
    } catch (e) {
      const m = (e as Error).message;
      setError(isClash(m) ? "Someone else changed this visit. Close and open it again to see the latest; nothing was cancelled." : m);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open size="sm" title={`Cancel visit at ${v.party.name}`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="danger" busy={busy} disabled={!reason.trim()} onClick={() => void go()}>Cancel visit</Button></>}>
      <div className="form">
        {error ? <Banner tone="danger" title="Not cancelled">{error}</Banner> : null}
        <p>The visit stays in the history, marked cancelled. Visits are never deleted.</p>
        <Field label="Why" required>{(p) => <TextInput {...p} maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} />}</Field>
      </div>
    </Dialog>
  );
}

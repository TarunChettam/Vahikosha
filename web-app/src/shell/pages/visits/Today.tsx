// Today's visits, made for a phone in the field: the day's plan as large stop cards, Check in
// (which takes the location once, at that moment, for that visit only), the outcome sheet, Take
// order and Record receipt linked to the visit, Visit another party, Skip with a reason, and
// progress. Needs Vahikosha; the offline desk records visits with no signal.

import { useEffect, useMemo, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Dialog, EmptyState, Field, Icon, Loading, TextInput } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { EntryDialog, PartyPicker } from "../money/Entries";
import { inr, type PartyRef } from "../money/shared";
import { takeLocationOnce } from "./geo";
import {
  LOCATION_TEXT, SKIP_REASONS, areaText, checkInInput, isNetwork, lastVisitText, latestVisit, linkPatch, makeVisitId, progressPercent,
  progressText, stopActions, suggestedOutcome, telHref, whereText,
} from "./logic";
import { CompanySelect, FarChip, LateChip, LoadError, LoadedNote, OutcomeBadge, VisitTime } from "./shared";
import { FilesBadge } from "../attachments/Attachments";
import type { Outcome, Plan, PlanStop, Visit, VisitInput, VisitLink, VisitList } from "./types";
import { OutcomeSheet } from "./VisitSheet";

export const LOCATION_NOTE = "Location is taken only now, once, for this visit.";

type Target = { workspaceId: string; partyId: string; partyName: string; planStopId: string | null };
/** A check-in that did not reach the server: sent again as it is (same ID, same reading). */
type Unsent = { body: VisitInput; name: string; error: string; network: boolean };
type LinkState = { visitId: string; kind: VisitLink["kind"]; targetId: string; label: string } ;

export function Today({ online, onTakeOrder, orderSaved, onOrderLinked, onPlan }: {
  online: boolean;
  /** Open the order form for the visit's party (the section shows it in place of this screen). */
  onTakeOrder: (v: Visit) => void;
  /** An order saved from that form, to link to its visit. */
  orderSaved: { visitId: string; docId: string } | null;
  onOrderLinked: () => void;
  onPlan: () => void;
}) {
  const s = useSession();
  const plan = useLoad<Plan>(s.ws("/visit-plans"));
  // Visits today that are not on a planned stop (Visit another party), so their outcome can be added.
  const today = plan.data?.today ?? null;
  const mine = useLoad<VisitList>(today ? s.ws(`/visits?from=${today}&to=${today}&person_id=${encodeURIComponent(s.me.user.id)}`) : null);
  const reloadAll = () => (void plan.reload(), void mine.reload());
  const [loadedAt, setLoadedAt] = useState<number | null>(null);
  useEffect(() => {
    if (plan.data) setLoadedAt(Date.now());
  }, [plan.data]);
  const [checking, setChecking] = useState<{ key: string; step: "location" | "saving" } | null>(null);
  const [unsent, setUnsent] = useState<Unsent | null>(null);
  /** focus: the id of the heading that takes focus when the sheet closes (never the page body). */
  const [sheet, setSheet] = useState<{ visit: Visit; suggest?: Outcome | ""; focus?: string } | null>(null);
  const [skipping, setSkipping] = useState<PlanStop | null>(null);
  const [other, setOther] = useState(false);
  const [receiving, setReceiving] = useState<Visit | null>(null);
  const [linkNote, setLinkNote] = useState<{ ok: boolean; text: string; retry?: LinkState } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => void (live.current = false);
  }, []);

  const canOrder = s.can("sales", "create");
  const canReceipt = s.can("receivables", "create");
  const receiptParty = useMemo<PartyRef | null>(() => (receiving ? { id: receiving.party.id, name: receiving.party.name } : null), [receiving]);

  async function send(body: VisitInput, name: string) {
    setChecking({ key: body.plan_stop_id ?? body.party_id, step: "saving" });
    try {
      const v = await bridge.api<Visit>("POST", s.ws("/visits"), body);
      setUnsent(null);
      setSheet({ visit: v, focus: headingFor(v) });
      reloadAll();
    } catch (e) {
      setUnsent({ body, name, error: (e as Error).message, network: isNetwork(e, online) });
    } finally {
      setChecking(null);
    }
  }

  async function checkIn(t: Target) {
    setError(null);
    setLinkNote(null);
    const now = Date.now();
    setChecking({ key: t.planStopId ?? t.partyId, step: "location" });
    const geo = await takeLocationOnce();
    if (!live.current) return;
    await send(checkInInput({ id: makeVisitId(), workspaceId: t.workspaceId, partyId: t.partyId, planStopId: t.planStopId, now, geo }), t.partyName);
  }

  /** Add an order or receipt to the visit's links. Links are only ever added, so this goes with
   *  the visit's latest version (fetched first), and tries once more if it changed meanwhile. */
  async function link(l: LinkState, attempt = 0): Promise<void> {
    try {
      const cur = await bridge.api<Visit>("GET", s.ws(`/visits/${l.visitId}`));
      const v = await bridge.api<Visit>("PATCH", s.ws(`/visits/${l.visitId}`), linkPatch(l.kind, l.targetId, cur.version));
      setLinkNote({ ok: true, text: `${l.label} linked to the visit at ${v.party.name}.` });
      setSheet({ visit: v, suggest: suggestedOutcome(v.outcome, l.kind), focus: headingFor(v) });
      reloadAll();
    } catch (e) {
      const m = (e as Error & { status?: number }).message;
      if (attempt === 0 && (e as { status?: number }).status === 409) return link(l, 1);
      setLinkNote({ ok: false, text: `${l.label} is saved, but it could not be linked to the visit: ${m}`, retry: l });
    }
  }

  // Back from the order form with a saved order: link it to its visit.
  useEffect(() => {
    if (!orderSaved) return;
    onOrderLinked();
    void link({ visitId: orderSaved.visitId, kind: "order", targetId: orderSaved.docId, label: "The order" });
  }, [orderSaved]); // eslint-disable-line react-hooks/exhaustive-deps

  async function stopAction(stop: PlanStop, action: "skip" | "unskip", reason?: string) {
    setBusy(`${action}:${stop.id}`);
    setError(null);
    try {
      plan.setData(await bridge.api<Plan>("POST", s.ws(`/visit-plans/stops/${stop.id}/${action}`), action === "skip" ? { reason } : undefined));
      setSkipping(null);
      return null;
    } catch (e) {
      return (e as Error).message;
    } finally {
      setBusy(null);
    }
  }

  /** The heading of the card a visit belongs to: its planned stop, else its "other visit" card. */
  function headingFor(v: Visit): string {
    return v.plan_stop_id && plan.data?.stops.some((x) => x.id === v.plan_stop_id) ? `stop-${v.plan_stop_id}` : `ov-${v.id}`;
  }
  /** Close the sheet and put focus on the card's heading once the dialog has gone. */
  function closeSheet() {
    const id = sheet?.focus ?? (sheet ? headingFor(sheet.visit) : null);
    setSheet(null);
    if (!id) return;
    const go = (n: number) => requestAnimationFrame(() => {
      const el = document.getElementById(id);
      if (el) el.focus();
      else if (n < 10) go(n + 1);
    });
    // After the dialog's own focus return (one frame), and after the reload has drawn the card.
    requestAnimationFrame(() => go(0));
  }

  const sheetExtras = (v: Visit) => {
    const elsewhere = v.workspace_id !== s.workspaceId;
    return {
      onTakeOrder: canOrder && !elsewhere ? (x: Visit) => (setSheet(null), onTakeOrder(x)) : undefined,
      onReceipt: canReceipt && !elsewhere ? (x: Visit) => (setSheet(null), setReceiving(x)) : undefined,
      elsewhere: elsewhere && (canOrder || canReceipt) ? { company: v.company.name ?? "that company", onSwitch: () => s.openCompany(v.workspace_id, "routes") } : null,
    };
  };

  if (plan.error && !plan.data) return <LoadError what="today's plan" error={plan.error} onRetry={() => void plan.reload()} />;
  if (!plan.data) return <Loading label="Opening today's plan" />;
  const p = plan.data;
  const canEdit = p.can.edit && online;
  const many = new Set(p.stops.map((x) => x.workspace_id)).size > 1 || s.sameOrg.length > 1;
  const planned = new Set(p.stops.map((x) => x.id));
  const others = (mine.data?.visits ?? []).filter((v) => !v.plan_stop_id || !planned.has(v.plan_stop_id));

  return (
    <div className="form">
      <div className="vs-progress">
        <div className="vs-progress-head">
          <span className="vs-progress-text" aria-live="polite">{progressText(p.progress)}</span>
          <LoadedNote at={loadedAt} busy={plan.loading} onRefresh={() => void plan.reload()} />
        </div>
        {p.progress.total ? <progress max={100} value={progressPercent(p.progress)} aria-label={`Today's progress: ${progressText(p.progress)}`} /> : null}
      </div>

      {linkNote ? (
        <Banner tone={linkNote.ok ? "success" : "danger"}
          action={linkNote.retry ? <Button size="sm" icon="refresh" onClick={() => void link(linkNote.retry!)}>Link again</Button> : <Button size="sm" variant="ghost" onClick={() => setLinkNote(null)}>Close</Button>}>
          {linkNote.text}
        </Banner>
      ) : null}
      {unsent ? (
        <Banner tone="danger" title={unsent.network ? `Check-in at ${unsent.name} not saved yet` : `Check-in at ${unsent.name} not saved`}
          action={unsent.network
            ? <Button size="sm" icon="refresh" busy={!!checking} disabled={!online} onClick={() => void send(unsent.body, unsent.name)}>Try again</Button>
            : <Button size="sm" variant="ghost" onClick={() => setUnsent(null)}>Close</Button>}>
          {unsent.network ? "Vahikosha did not answer. Nothing is lost: Try again sends the same check-in, with the time and location already taken." : unsent.error}
        </Banner>
      ) : null}
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {!p.can.edit ? <Banner tone="info">You can see this plan but not record visits. Recording needs Sales: create, Receivables: create or Routes: edit; ask your Owner.</Banner> : null}
      {p.hidden_stops ? <p className="cell-sub">{p.hidden_stops} more stop{p.hidden_stops === 1 ? " is" : "s are"} on this plan in companies or parties your role cannot see.</p> : null}

      {p.can.edit ? (
        <div className="vs-today-actions">
          <Button icon="add" disabled={!canEdit || !!checking} onClick={() => setOther(true)}>Visit another party</Button>
        </div>
      ) : null}

      <h2 className="vs-section-title">Today's stops</h2>
      {!p.stops.length ? (
        <EmptyState icon="route" title="No visits planned for today"
          action={p.can.edit ? <Button variant="primary" icon="route" onClick={onPlan}>Plan today's visits</Button> : undefined}>
          <p>{p.can.edit ? "Load a beat or add parties on Visit plans, or use Visit another party for an unplanned visit." : "Nothing is planned for you today."}</p>
        </EmptyState>
      ) : (
        <ol className="vs-stops" aria-label="Today's stops">
          {p.stops.map((stop, i) => (
            <StopCard key={stop.id} n={i + 1} stop={stop} many={many} meId={s.me.user.id} canEdit={canEdit}
              checking={checking?.key === stop.id ? checking.step : checking ? "other" : null}
              busy={busy}
              onCheckIn={() => void checkIn({ workspaceId: stop.workspace_id, partyId: stop.party.id, partyName: stop.party.name, planStopId: stop.id })}
              onSkip={() => setSkipping(stop)}
              onUnskip={() => void stopAction(stop, "unskip").then((m) => m && setError(m))}
              onOutcome={(v) => setSheet({ visit: v, focus: `stop-${stop.id}` })} />
          ))}
        </ol>
      )}

      {others.length ? (
        <>
          <h2 className="vs-section-title">Other visits today</h2>
          <ul className="vs-stops" aria-label="Other visits today">
            {others.map((v) => (
              <li key={v.id} className="vs-stop vs-stop-visited" aria-labelledby={`ov-${v.id}`}>
                <div className="vs-stop-head vs-stop-head-2">
                  <div>
                    <h3 className="vs-stop-party" id={`ov-${v.id}`} tabIndex={-1}>{v.party.name}</h3>
                    <p className="vs-stop-sub">{[many ? v.company.name : null, "Not on the plan"].filter(Boolean).join(" · ")}</p>
                  </div>
                  <Badge tone="success">Visited</Badge>
                </div>
                <div className="vs-visit-line">
                  <VisitTime v={v} />
                  {v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" />
                  <FarChip v={v} />
                  <LateChip v={v} />
                  {v.location_status !== "ok" ? <span className="cell-sub">{LOCATION_TEXT[v.location_status]}</span> : null}
                </div>
                {v.can.edit && v.status === "ok" ? (
                  <div className="vs-stop-actions">
                    <Button variant={v.outcome ? "secondary" : "primary"} icon="edit" onClick={() => setSheet({ visit: v, focus: `ov-${v.id}` })}>{v.outcome ? "Change outcome" : "Add outcome"}</Button>
                  </div>
                ) : null}
              </li>
            ))}
          </ul>
        </>
      ) : mine.error && !mine.data ? <p className="cell-sub">Other visits today could not be loaded. <Button size="sm" variant="ghost" onClick={() => void mine.reload()}>Try again</Button></p> : null}

      {checking && checking.key && !p.stops.some((x) => x.id === checking.key) ? (
        <p className="vs-checking" role="status"><span className="spinner" aria-hidden />{checking.step === "location" ? "Taking the location once…" : "Saving the check-in…"}</p>
      ) : null}

      {sheet ? (
        <OutcomeSheet key={`${sheet.visit.id}:${sheet.visit.version}`} visit={sheet.visit} suggest={sheet.suggest}
          onClose={closeSheet} onSaved={reloadAll} extras={sheetExtras(sheet.visit)} />
      ) : null}
      {skipping ? <SkipDialog stop={skipping} busy={busy === `skip:${skipping.id}`} onClose={() => setSkipping(null)} onSkip={(r) => stopAction(skipping, "skip", r)} /> : null}
      {other ? <OtherPartyDialog onClose={() => setOther(false)} onCheckIn={(t) => (setOther(false), void checkIn(t))} /> : null}
      <EntryDialog open={!!receiving} kind="receipt" party={receiptParty} onClose={() => setReceiving(null)}
        onSaved={(e) => {
          const v = receiving;
          setReceiving(null);
          if (v) void link({ visitId: v.id, kind: "money", targetId: e.id, label: "The receipt" });
        }} />
    </div>
  );
}

function StopCard({ n, stop, many, meId, canEdit, checking, busy, onCheckIn, onSkip, onUnskip, onOutcome }: {
  n: number; stop: PlanStop; many: boolean; meId: string; canEdit: boolean; checking: "location" | "saving" | "other" | null; busy: string | null;
  onCheckIn: () => void; onSkip: () => void; onUnskip: () => void; onOutcome: (v: Visit) => void;
}) {
  const a = stopActions(stop, canEdit);
  const last = latestVisit(stop);
  const area = areaText(stop.party);
  const tel = telHref(stop.party.phone);
  const headId = `stop-${stop.id}`;
  return (
    <li className={`vs-stop vs-stop-${stop.status}`} aria-labelledby={headId}>
      <div className="vs-stop-head">
        <span className="vs-stop-n" aria-hidden>{n}</span>
        <div>
          <h3 className="vs-stop-party" id={headId} tabIndex={-1}>{stop.party.name}</h3>
          <p className="vs-stop-sub">{[many ? stop.company.name : null, area, stop.route?.name ? `Beat: ${stop.route.name}` : null].filter(Boolean).join(" · ") || " "}</p>
        </div>
        {stop.status === "visited" ? <Badge tone="success">Visited</Badge> : stop.status === "skipped" ? <Badge tone="neutral">Skipped</Badge> : <Badge tone="info">Planned</Badge>}
      </div>
      <dl className="vs-facts">
        {stop.balance_receivable_paise != null ? <><dt>To receive</dt><dd className="num">{inr(stop.balance_receivable_paise)}</dd></> : null}
        {stop.pending_orders ? <><dt>Open orders</dt><dd>{stop.pending_orders}</dd></> : null}
        <dt>Last visit</dt><dd>{lastVisitText(stop.last_visit, meId)}</dd>
        {stop.status === "skipped" && stop.skip_reason ? <><dt>Skipped</dt><dd>{stop.skip_reason}</dd></> : null}
        {stop.party.archived ? <><dt>Party</dt><dd>Archived</dd></> : null}
      </dl>
      {tel ? <a className="link-btn" href={tel}><Icon name="phone" size={16} /> <span>Call {stop.party.phone}</span></a> : null}
      {stop.visits.length ? (
        <ul className="vs-visit-lines" aria-label="Visits at this stop">
          {stop.visits.map((v) => (
            <li key={v.id} className="vs-visit-line">
              <span>{v.status === "cancelled" ? <s><VisitTime v={v} /></s> : <VisitTime v={v} />}</span>
              {v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" />
              <FarChip v={v} />
              <LateChip v={v} />
              {v.location_status !== "ok" ? <span className="cell-sub">{LOCATION_TEXT[v.location_status]}</span> : null}
              {v.person.id !== meId && v.person.name ? <span className="cell-sub">by {v.person.name}</span> : null}
            </li>
          ))}
        </ul>
      ) : null}
      {checking === "location" || checking === "saving" ? (
        <p className="vs-checking" role="status"><span className="spinner" aria-hidden />{checking === "location" ? "Taking the location once…" : "Saving the check-in…"}</p>
      ) : null}
      <div className="vs-stop-actions">
        {a.checkIn ? <Button variant="primary" icon="visit" busy={checking === "location" || checking === "saving"} disabled={!!checking} onClick={onCheckIn}>Check in</Button> : null}
        {a.outcome && last ? <Button variant={a.checkIn ? "secondary" : "primary"} icon="edit" onClick={() => onOutcome(last)}>{last.outcome ? "Change outcome" : "Add outcome"}</Button> : null}
        {a.skip ? <Button variant="ghost" disabled={!!checking} onClick={onSkip}>Skip</Button> : null}
        {a.unskip ? <Button variant="ghost" busy={busy === `unskip:${stop.id}`} onClick={onUnskip}>Undo skip</Button> : null}
      </div>
      {a.checkIn ? <p className="vs-loc-note"><Icon name="status-info" size={16} /><span>{LOCATION_NOTE}</span></p> : null}
      {last && last.location_status === "ok" && !a.checkIn ? <p className="cell-sub">{whereText(last)}</p> : null}
    </li>
  );
}

function SkipDialog({ stop, busy, onClose, onSkip }: { stop: PlanStop; busy: boolean; onClose: () => void; onSkip: (reason: string) => Promise<string | null> }) {
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [tried, setTried] = useState(false);
  const go = async () => {
    setTried(true);
    if (!reason.trim()) return;
    setError(await onSkip(reason.trim()));
  };
  return (
    <Dialog open size="sm" title={`Skip ${stop.party.name}`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" busy={busy} onClick={() => void go()}>Skip this stop</Button></>}>
      <div className="form">
        {error ? <Banner tone="danger" title="Not skipped">{error}</Banner> : null}
        <div className="vs-reasons" role="group" aria-label="Common reasons">
          {SKIP_REASONS.map((r) => <Button key={r} size="sm" variant={reason === r ? "primary" : "secondary"} aria-pressed={reason === r} onClick={() => setReason(r)}>{r}</Button>)}
        </div>
        <Field label="Reason" required error={tried && !reason.trim() ? "Say why this stop is skipped." : null}>
          {(p) => <TextInput {...p} maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} />}
        </Field>
      </div>
    </Dialog>
  );
}

function OtherPartyDialog({ onClose, onCheckIn }: { onClose: () => void; onCheckIn: (t: Target) => void }) {
  const s = useSession();
  const [co, setCo] = useState(s.workspaceId);
  const [party, setParty] = useState<PartyRef | null>(null);
  const [tried, setTried] = useState(false);
  return (
    <Dialog open title="Visit another party" onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Back</Button><Button variant="primary" icon="visit" onClick={() => (setTried(true), party && onCheckIn({ workspaceId: co, partyId: party.id, partyName: party.name, planStopId: null }))}>Check in</Button></>}>
      <div className="form">
        <p className="cell-sub">For a party that is not on today's plan.</p>
        {s.sameOrg.length > 1 ? <Field label="Company">{(f) => <CompanySelect id={f.id} value={co} onChange={(v) => (setCo(v), setParty(null))} />}</Field> : null}
        <Field label="Party" required error={tried && !party ? "Choose the party you are visiting." : null}>
          {() => <PartyPicker ws={co} value={party} onChange={setParty} autoFocus />}
        </Field>
        <p className="vs-loc-note"><Icon name="status-info" size={16} /><span>{LOCATION_NOTE}</span></p>
      </div>
    </Dialog>
  );
}

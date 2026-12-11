// Today's visits with no signal: the day's plan from the phone's copy, check-in at a party (one
// location reading, at that moment), the visit's outcome, and visits to parties not on the plan.
// Each check-in and each outcome change is saved in the encrypted outbox at once and sent when
// the phone is back online (see visitsPack.ts and outbox.ts). Nothing goes to Tally from here.

import { FormEvent, useMemo, useState } from "react";
import { Badge, Banner, Button, Card, EmptyState, Field, Icon, TextInput } from "../ui/kit";
import { SearchBox, useDebounced } from "../ui/list";
import { dmy } from "../ui/money";
import { inr } from "../shell/pages/money/shared";
import { LOCATION_WORD, Reading, takeLocationOnce } from "./geo";
import { indiaDate } from "./outbox";
import { packAge } from "./salesPack";
import { saveCheckIn, saveOutcome } from "./store";
import { AddOfflinePhoto } from "./OfflinePhotos";
import { visitTarget } from "./photos";
import type { OutboxItem } from "./outbox";
import type { OfflineData } from "./store";
import { canRecord, changeOffline, dayVisits, earlierVisits, OUTCOMES, OUTCOME_WORD, outcomeWord, PackStop, planFor, progress, ShownVisit, VisitsPack } from "./visitsPack";

const TOUCH = { minHeight: 44 } as const;
const when = (ms: number) => new Intl.DateTimeFormat("en-IN", { dateStyle: "medium", timeStyle: "short" }).format(ms);
const time = (ms: number) => new Intl.DateTimeFormat("en-IN", { timeStyle: "short" }).format(ms);
const telHref = (p: string) => `tel:${p.replace(/[^\d+]/g, "")}`;

type Target = { workspace_id: string; company: string | null; party: { id: string; name: string }; plan_stop_id: string | null };

export function OfflineVisits({ data, onChange }: { data: OfflineData; onChange: () => void }) {
  const pack = data.visits ?? null;
  const [checking, setChecking] = useState<string | null>(null);
  const [sheet, setSheet] = useState<{ visit: ShownVisit; reading?: Reading } | null>(null);
  const [another, setAnother] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!pack) {
    return (
      <EmptyState icon="visit" title="No visit plan on this phone yet">
        <p>Open Vahikosha once while online and signed in. Today's and tomorrow's plan, and your parties, are then kept on this phone.</p>
      </EmptyState>
    );
  }
  const now = Date.now();
  const { plan, day, stale } = planFor(pack, now);
  const visits = dayVisits(pack, data, day);
  const prog = progress(plan, visits);
  const many = pack.companies.length > 1;
  const stopIds = new Set(plan?.stops.map((s) => s.id) ?? []);
  const others = visits.filter((v) => !v.plan_stop_id || !stopIds.has(v.plan_stop_id));
  const earlier = earlierVisits(data, day);
  const age = packAge(pack.made_at, now);
  const anyRecord = pack.companies.some((c) => c.can_record !== false);

  async function checkIn(t: Target, key: string) {
    setError(null);
    setChecking(key);
    try {
      // One reading, now, for this visit only. A refusal or timeout still saves the visit.
      const reading = await takeLocationOnce();
      const id = crypto.randomUUID();
      const at = Date.now();
      await saveCheckIn({ id, ...t, location: reading.location, location_status: reading.location_status }, at);
      setSheet({
        reading,
        visit: {
          id, ...t, checked_in_at: at, location_status: reading.location_status, accuracy_m: reading.location?.accuracy_m ?? null,
          outcome: null, note: null, next_visit_on: null, pending: true, version: null,
        },
      });
      setAnother(false);
      onChange();
    } catch (e) {
      setError(`The check-in was not saved on this phone: ${(e as Error)?.message ?? "try again"}.`);
    } finally {
      setChecking(null);
    }
  }

  return (
    <div className="stack">
      <div className="toolbar">
        <div>
          <div className="cell-main">{plan ? `${prog.visited} of ${prog.total} visited${prog.skipped ? ` · ${prog.skipped} skipped` : ""}` : "No plan for today"}</div>
          <div className="cell-sub"><Icon name="stale-data" size={16} /> Plan as of {when(pack.made_at)} ({age.text}). {dmy(day)}</div>
        </div>
        <span className="topbar-spacer" />
        {anyRecord ? <Button icon="add" style={TOUCH} onClick={() => (setAnother((a) => !a), setSheet(null))} aria-expanded={another}>Visit another party</Button> : null}
      </div>
      {stale ? (
        <Banner tone="warning" title={`This copy was made on ${dmy(pack.today)}`}>
          {plan ? "Today's plan may have changed since." : "It has no plan for today."} Open Vahikosha online to get today's plan. Visits you record here are kept and sent all the same.
        </Banner>
      ) : null}
      <p className="cell-sub"><Icon name="status-info" size={16} /> Location is taken only when you check in, once, for that visit. It is never tracked.</p>
      {error ? <Banner tone="danger">{error}</Banner> : null}
      {sheet ? <OutcomeSheet key={sheet.visit.id} visit={sheet.visit} reading={sheet.reading} outbox={data.outbox} onPhoto={onChange} onDone={() => (setSheet(null), onChange())} /> : null}
      {!anyRecord ? <p className="cell-sub">Your role can see this plan but cannot record visits.</p> : null}
      {another && anyRecord ? <AnotherParty pack={pack} busy={checking} onPick={(t) => {
        // A party on today's plan is checked in at its stop.
        const stop = plan?.stops.find((s) => s.workspace_id === t.workspace_id && s.party.id === t.party.id);
        void checkIn({ ...t, plan_stop_id: stop?.id ?? null }, `p:${t.workspace_id}:${t.party.id}`);
      }} onClose={() => setAnother(false)} /> : null}
      {plan && plan.stops.length ? (
        <ul className="plain-list stack-sm">
          {plan.stops.map((s) => (
            <StopCard key={s.id} stop={s} pack={pack} many={many} outbox={data.outbox} onPhoto={onChange} visits={visits.filter((v) => v.plan_stop_id === s.id)} now={now} busy={checking === `s:${s.id}`} disabled={!!checking}
              onCheckIn={() => void checkIn({ workspace_id: s.workspace_id, company: s.company.name, party: { id: s.party.id, name: s.party.name }, plan_stop_id: s.id }, `s:${s.id}`)}
              onOutcome={(v) => (setSheet({ visit: v }), setAnother(false))} />
          ))}
        </ul>
      ) : (
        <EmptyState icon="route" title="No stops planned for today">
          <p>Use "Visit another party" to record a visit. Your manager can plan your day in Vahikosha.</p>
        </EmptyState>
      )}
      {plan?.hidden_stops ? <p className="cell-sub">{plan.hidden_stops} more stop{plan.hidden_stops === 1 ? "" : "s"} on this plan {plan.hidden_stops === 1 ? "is" : "are"} for parties you cannot see.</p> : null}
      {others.length ? (
        <Card title={`Other visits today (${others.length})`}>
          <ul className="plain-list rank-list">
            {others.map((v) => <VisitLine key={v.id} visit={v} pack={pack} many={many} now={now} outbox={data.outbox} onPhoto={onChange} onOutcome={() => (setSheet({ visit: v }), setAnother(false))} />)}
          </ul>
        </Card>
      ) : null}
      {earlier.length ? (
        <Card title={`Earlier visits from this phone (${earlier.length})`}>
          <ul className="plain-list rank-list">
            {earlier.map((v) => <VisitLine key={v.id} visit={v} pack={pack} many={many} now={now} outbox={data.outbox} onPhoto={onChange} showDay onOutcome={() => (setSheet({ visit: v }), setAnother(false))} />)}
          </ul>
        </Card>
      ) : null}
    </div>
  );
}

function StopCard({ stop, pack, many, visits, now, busy, disabled, onCheckIn, onOutcome, outbox, onPhoto }: {
  stop: PackStop; pack: VisitsPack; many: boolean; visits: ShownVisit[]; now: number; busy: boolean; disabled: boolean; onCheckIn: () => void; onOutcome: (v: ShownVisit) => void;
  outbox: OutboxItem[]; onPhoto: () => void;
}) {
  const accepted = visits.filter((v) => !v.refused);
  const notAccepted = visits.filter((v) => v.refused);
  const visited = stop.status === "visited" || accepted.length > 0;
  const place = [stop.party.address, stop.party.city].filter(Boolean).join(", ");
  const recordable = canRecord(pack, stop.workspace_id);
  const last = accepted[accepted.length - 1];
  const change = last ? changeOffline(last, now, pack) : null;
  return (
    <li className="card">
      <div className="stack-sm">
        <div className="list-card">
          <div className="list-card-main">
            {many && stop.company.name ? <span className="cell-sub">{stop.company.name}</span> : null}
            <span className="cell-main">{stop.party.name}</span>
            {place ? <span className="cell-sub">{place}</span> : null}
          </div>
          <div className="list-card-side">
            {visited ? <Badge tone="success">Visited</Badge> : notAccepted.length ? <Badge tone="danger">Not accepted</Badge> : stop.status === "skipped" ? <Badge tone="warning">Skipped</Badge> : <Badge>Planned</Badge>}
          </div>
        </div>
        <div className="cell-sub">
          {[
            stop.balance_receivable_paise != null ? `Owes ${inr(stop.balance_receivable_paise)}` : null,
            stop.pending_orders ? `${stop.pending_orders} pending order${stop.pending_orders === 1 ? "" : "s"}` : null,
            stop.last_visit ? `Last visit ${dmy(stop.last_visit.date)}${stop.last_visit.outcome ? ` (${outcomeWord(stop.last_visit.outcome)})` : ""}` : "Not visited before",
            stop.route?.name ? `Beat: ${stop.route.name}` : null,
          ].filter(Boolean).join(" · ")}
        </div>
        {last && change && !change.ok ? <div className="cell-sub">{change.why}</div> : null}
        {!visited && !recordable ? <div className="cell-sub">Your role cannot record visits in this company.</div> : null}
        {stop.status === "skipped" && stop.skip_reason && !visited ? <div className="cell-sub">Skipped: {stop.skip_reason}</div> : null}
        {visits.map((v) => (
          <div key={v.id} className="cell-sub">
            Checked in {time(v.checked_in_at)} · {LOCATION_WORD[v.location_status] ?? v.location_status} · {outcomeWord(v.outcome)}
            {v.refused ? <> · <Badge tone="danger">Not accepted</Badge></> : v.pending ? <> · <Badge tone="info">Saved on phone</Badge></> : null}
            {v.refused ? <div style={{ color: "var(--vk-color-danger)" }}>Vahikosha did not accept this check-in: {v.refused} Try again or remove it under "Waiting to be sent".</div> : null}
          </div>
        ))}
        <div className="filters">
          {!visited && !notAccepted.length && recordable ? (
            <Button variant="primary" icon="visit" style={TOUCH} busy={busy} disabled={disabled && !busy} onClick={onCheckIn}>{busy ? "Taking location…" : "Check in"}</Button>
          ) : null}
          {last && change?.ok ? <Button icon="edit" style={TOUCH} onClick={() => onOutcome(last)}>{last.outcome ? "Change outcome" : "Add outcome"}</Button> : null}
          {stop.party.phone ? <a className="btn btn-ghost" style={TOUCH} href={telHref(stop.party.phone)}><Icon name="phone" size={16} /> <span>Call</span></a> : null}
        </div>
        {last && recordable ? <AddOfflinePhoto compact target={visitTarget(last)} outbox={outbox} onSaved={onPhoto} /> : null}
      </div>
    </li>
  );
}

function VisitLine({ visit: v, pack, many, now, showDay, onOutcome, outbox, onPhoto }: {
  visit: ShownVisit; pack: VisitsPack; many: boolean; now: number; showDay?: boolean; onOutcome: () => void; outbox: OutboxItem[]; onPhoto: () => void;
}) {
  return (
    <li>
      <div>
        <div className="cell-main">{v.party.name}{many && v.company ? ` · ${v.company}` : ""}</div>
        <div className="cell-sub">Checked in {showDay ? `${dmy(indiaDate(v.checked_in_at))} ` : ""}{time(v.checked_in_at)} · {LOCATION_WORD[v.location_status] ?? v.location_status} · {outcomeWord(v.outcome)}</div>
        {v.refused ? <div className="cell-sub" style={{ color: "var(--vk-color-danger)" }}>Vahikosha did not accept this check-in: {v.refused}</div>
          : (() => { const c = changeOffline(v, now, pack); return c.ok ? null : <div className="cell-sub">{c.why}</div>; })()}
        {!v.refused && canRecord(pack, v.workspace_id) ? <AddOfflinePhoto compact target={visitTarget(v)} outbox={outbox} onSaved={onPhoto} /> : null}
      </div>
      <div className="fu-actions">
        {v.refused ? <Badge tone="danger">Not accepted</Badge> : v.pending ? <Badge tone="info">Saved on phone</Badge> : <Badge tone="success">Sent</Badge>}
        {!v.refused && changeOffline(v, now, pack).ok ? <Button size="sm" style={TOUCH} onClick={onOutcome}>{v.outcome ? "Change outcome" : "Add outcome"}</Button> : null}
      </div>
    </li>
  );
}

/** The visit's outcome: chips, a note, the next visit date. Saved as its own outbox item, sent
 *  after the check-in. */
function OutcomeSheet({ visit, reading, onDone, outbox, onPhoto }: { visit: ShownVisit; reading?: Reading; onDone: () => void; outbox: OutboxItem[]; onPhoto: () => void }) {
  const [outcome, setOutcome] = useState<string | null>(visit.outcome);
  const [note, setNote] = useState(visit.note ?? "");
  const [next, setNext] = useState(visit.next_visit_on ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const today = indiaDate(Date.now());
  const loc = reading
    ? reading.location_status === "ok"
      ? `Location taken${reading.location ? ` (within ${Math.round(reading.location.accuracy_m)} m)` : ""}.`
      : `${LOCATION_WORD[reading.location_status]}: the visit is saved without it.`
    : null;
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!outcome) return setError("Choose what happened.");
    if (next && next < today) return setError("The next visit cannot be in the past.");
    const change = { outcome, note: note.trim() || null, next_visit_on: next || null };
    if (change.outcome === visit.outcome && change.note === visit.note && change.next_visit_on === visit.next_visit_on) return onDone();
    setBusy(true);
    try {
      await saveOutcome(visit, change, visit.version);
      onDone();
    } catch (err) {
      setError(`Not saved on this phone: ${(err as Error)?.message ?? "try again"}.`);
      setBusy(false);
    }
  }
  return (
    <Card title={`${visit.party.name}: what happened?`} actions={<Button size="sm" variant="ghost" onClick={onDone}>Later</Button>}>
      <form className="form" onSubmit={submit}>
        <p className="cell-sub">Checked in {time(visit.checked_in_at)}{loc ? ` · ${loc}` : ""} The check-in is saved on this phone.</p>
        {error ? <Banner tone="danger">{error}</Banner> : null}
        <div role="group" aria-label="Outcome" className="filters">
          {OUTCOMES.map((o) => (
            <Button key={o} style={TOUCH} variant={outcome === o ? "primary" : "secondary"} aria-pressed={outcome === o} onClick={() => setOutcome(o)}>{OUTCOME_WORD[o]}</Button>
          ))}
        </div>
        <Field label="Note">{(p) => <TextInput {...p} style={TOUCH} maxLength={2000} value={note} onChange={(e) => setNote(e.target.value)} />}</Field>
        <Field label="Next visit on" hint={outcome === "follow_up" ? "A follow-up is made for this date when the visit reaches Vahikosha." : undefined}>
          {(p) => <TextInput {...p} style={TOUCH} type="date" min={today} value={next} onChange={(e) => setNext(e.target.value)} />}
        </Field>
        <AddOfflinePhoto target={visitTarget(visit)} outbox={outbox} onSaved={onPhoto} />
        <div><Button type="submit" variant="primary" icon="approve" style={TOUCH} busy={busy}>Save on this phone</Button></div>
      </form>
    </Card>
  );
}

/** A visit to a party not on today's plan: any party in the person's scope from the phone's copy. */
function AnotherParty({ pack, busy, onPick, onClose }: { pack: VisitsPack; busy: string | null; onPick: (t: Target) => void; onClose: () => void }) {
  const [q, setQ] = useState("");
  const dq = useDebounced(q, 150);
  const many = pack.companies.length > 1;
  const shown = useMemo(() => {
    const t = dq.trim().toLowerCase();
    return pack.companies
      .filter((c) => c.can_record !== false)
      .flatMap((c) => c.parties.map((p) => ({ c, p })))
      .filter(({ p }) => !t || p.name.toLowerCase().includes(t) || (p.city ?? "").toLowerCase().includes(t) || (p.phone ?? "").includes(t))
      .slice(0, 60);
  }, [pack, dq]);
  return (
    <Card title="Visit another party" actions={<Button size="sm" variant="ghost" onClick={onClose}>Close</Button>}>
      <div className="stack-sm">
        <SearchBox value={q} onChange={setQ} placeholder="Find the party" />
        <p className="cell-sub">Checking in takes your location once, now, for this visit.</p>
        <ul className="fu-list">
          {shown.map(({ c, p }) => {
            const key = `p:${c.id}:${p.id}`;
            return (
              <li key={key} className="fu-row">
                <div className="fu-main">
                  <span className="cell-main">{p.name}</span>
                  <span className="cell-sub">{[many ? c.name : null, p.city].filter(Boolean).join(" · ") || " "}</span>
                </div>
                <Button size="sm" variant="primary" style={TOUCH} busy={busy === key} disabled={!!busy && busy !== key}
                  onClick={() => onPick({ workspace_id: c.id, company: c.name, party: { id: p.id, name: p.name }, plan_stop_id: null })}>
                  Check in
                </Button>
              </li>
            );
          })}
        </ul>
        {!shown.length ? <p className="muted">No party matches.</p> : null}
      </div>
    </Card>
  );
}

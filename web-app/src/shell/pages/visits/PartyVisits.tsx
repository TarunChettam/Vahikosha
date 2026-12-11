// The party page's Visits tab: the shop's saved location, the last visit, and the visits the
// viewer may see. "Set shop location from this visit" copies a good reading (100 m or better)
// from a visit to the party, for people who may change the party.

import { useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Dialog, EmptyState, Loading, formatDateTime } from "../../../ui/kit";
import { useSession } from "../../session";
import { useLoad } from "../../useLoad";
import { LOCATION_TEXT, dmyIso, isClash, lastVisitText, setLocationBlocker, timeText, whereText } from "./logic";
import { FarChip, LateChip, LoadError, MapLink, OutcomeBadge, VisitTime, useOnline } from "./shared";
import { FilesBadge } from "../attachments/Attachments";
import type { PartyVisits as Data, Visit } from "./types";
import { VisitDialog } from "./VisitSheet";
import "./visits.css";

export function PartyVisits({ partyId }: { partyId: string }) {
  const s = useSession();
  const d = useLoad<Data>(s.ws(`/parties/${partyId}/visits`));
  const online = useOnline();
  const [open, setOpen] = useState<string | null>(null);
  const [setting, setSetting] = useState<Visit | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [clashNote, setClashNote] = useState(false);

  async function setLocation(v: Visit) {
    setBusy(true);
    setError(null);
    try {
      // With the party's version as this tab read it: a change made meanwhile is never overwritten.
      await bridge.api("POST", s.ws(`/parties/${partyId}/location`), { visit_id: v.id, version: d.data?.party.version });
      setSetting(null);
      setDone(`Shop location set from the visit of ${dmyIso(v.visit_date)}${v.checked_in_at != null ? ` ${timeText(v.checked_in_at)}` : ""}. Later visits show their distance from it.`);
      await d.reload();
    } catch (e) {
      const m = (e as Error).message;
      if (isClash(m)) {
        setSetting(null);
        setDone(null);
        setClashNote(true);
        void d.reload();
      } else setError(m);
    } finally {
      setBusy(false);
    }
  }

  if (d.error && !d.data) return <LoadError what="this party's visits" error={d.error} onRetry={() => void d.reload()} />;
  if (!d.data) return <Loading label="Loading visits" />;
  const x = d.data;
  const loc = x.party.location;
  const canSet = x.can_set_location && online;
  return (
    <div className="form">
      {clashNote ? (
        <Banner tone="warning" title="Someone else changed this party" action={<Button size="sm" variant="ghost" onClick={() => setClashNote(false)}>Close</Button>}>
          Nothing was saved. The latest is shown now; set the location again if it is still needed.
        </Banner>
      ) : null}
      {done ? <Banner tone="success" action={<Button size="sm" variant="ghost" onClick={() => setDone(null)}>Close</Button>}>{done}</Banner> : null}
      <dl className="vs-facts">
        <dt>Shop location</dt>
        <dd>
          {loc ? (
            <>Saved{loc.set_by?.name ? ` by ${loc.set_by.name}` : ""}{loc.set_at ? ` on ${formatDateTime(loc.set_at)}` : ""} <MapLink loc={loc} label="Open map" /></>
          ) : (
            <span className="muted">Not saved yet{x.can_set_location ? ". Set it from a recent visit made at the shop with a good reading." : "."}</span>
          )}
        </dd>
        {x.can_see_visits !== false ? <><dt>Last visit</dt><dd>{lastVisitText(x.last_visit, s.me.user.id)}</dd></> : null}
      </dl>
      {x.can_see_visits === false ? (
        <p className="muted">Your role does not show visits at this party.</p>
      ) : !x.visits.length ? (
        <EmptyState icon="visit" title="No visits you can see">
          <p>Visits checked in at this party appear here.</p>
        </EmptyState>
      ) : (
        <>
          <div className="table-wrap sales-table">
            <table className="table table-compact">
              <thead><tr><th>When</th><th>Person</th><th>Outcome</th><th>Where</th><th><span className="sr-only">Actions</span></th></tr></thead>
              <tbody>
                {x.visits.map((v) => (
                  <tr key={v.id}>
                    <td className="nowrap"><button type="button" className="link-btn" onClick={() => setOpen(v.id)}>{dmyIso(v.visit_date)} <VisitTime v={v} /></button></td>
                    <td>{v.person.name ?? "—"}</td>
                    <td><span className="badge-stack">{v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" />{v.note ? <span className="cell-sub">{v.note}</span> : null}</span></td>
                    <td><span className="badge-stack"><FarChip v={v} /><LateChip v={v} /><span className="cell-sub">{whereText(v)}</span><MapLink loc={v.location} /></span></td>
                    <td className="actions"><SetButton v={v} show={canSet} onSet={() => setSetting(v)} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <ul className="sales-cards">
            {x.visits.map((v) => (
              <li key={v.id} className="tr-card">
                <div className="sales-card-top"><span className="cell-main">{dmyIso(v.visit_date)} <VisitTime v={v} /></span><span className="cell-sub">{v.person.name}</span></div>
                <span className="badge-stack">{v.status === "cancelled" ? <Badge>Cancelled</Badge> : <OutcomeBadge o={v.outcome} />}<FilesBadge count={v.attachments_count} noun="photo" /><FarChip v={v} /><LateChip v={v} /></span>
                <span className="cell-sub">{v.location_status === "ok" ? whereText(v) : LOCATION_TEXT[v.location_status]}</span>
                <div className="vs-stop-actions">
                  <button type="button" className="link-btn" onClick={() => setOpen(v.id)}>Details</button>
                  <MapLink loc={v.location} />
                </div>
                <SetButton v={v} show={canSet} onSet={() => setSetting(v)} />
              </li>
            ))}
          </ul>
          <p className="muted">{x.visits.length} visit{x.visits.length === 1 ? "" : "s"}{x.visits.length >= 200 ? " (the latest 200)" : ""}</p>
        </>
      )}
      {open ? <VisitDialog id={open} onClose={() => setOpen(null)} onChanged={() => void d.reload()} /> : null}
      {setting ? (
        <Dialog open size="sm" title="Set shop location from this visit" onClose={() => setSetting(null)}
          footer={<><Button variant="ghost" onClick={() => setSetting(null)}>Back</Button><Button variant="primary" busy={busy} onClick={() => void setLocation(setting)}>Set shop location</Button></>}>
          <div className="form">
            {error ? <Banner tone="danger" title="Not set">{error}</Banner> : null}
            <p>The reading taken at check-in on {dmyIso(setting.visit_date)} <VisitTime v={setting} /> by {setting.person.name ?? "—"} ({whereText(setting)}) becomes this shop's location{loc ? ", in place of the one saved now" : ""}.</p>
            <p className="cell-sub">Later visits show how far they were from it. The change is kept in the audit log.</p>
          </div>
        </Dialog>
      ) : null}
    </div>
  );
}

/** The button when the visit's reading can be used; otherwise a short reason for visits that have one. */
function SetButton({ v, show, onSet }: { v: Visit; show: boolean; onSet: () => void }) {
  if (!show || v.status !== "ok" || v.location_status !== "ok") return null;
  const why = setLocationBlocker(v);
  // Only a poor reading is worth a note on every row; old visits and others' rights stay quiet.
  if (why) return v.location && /accurate only/.test(why) ? <span className="cell-sub">{why}</span> : null;
  return <Button size="sm" icon="territory" onClick={onSet}>Set shop location from this visit</Button>;
}

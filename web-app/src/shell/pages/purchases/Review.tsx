// One supplier bill: its pages on the left, what was read on the right (stacked on a phone), the
// checks, and the steps: Save, Mark ready, Read again, Discard (with a reason), Reopen. While the
// bill is being read the screen shows the pages and asks again every few seconds. The server
// decides what this person may do (the bill's `can`) and runs every check again on each step.
// Nothing is written to Tally here; pushing comes in a later update.

import { useCallback, useEffect, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Badge, Banner, Button, Card, Dialog, Field, Icon, Loading, PageHeader, TextInput, formatDateTime } from "../../../ui/kit";
import { dmy, rupees } from "../../../ui/money";
import { useSession } from "../../session";
import { useOnline } from "../dispatch/shared";
import { BILL_PAGE_MAX_SIDE, DEFAULT_LIMITS, browserPainter, newClientId, prepareFile, PrepareError } from "../attachments/image";
import { explain as explainFile } from "../attachments/logic";
import { uploadFile } from "../attachments/useAttachments";
import { BillHeader, Totals } from "./BillForm";
import { Lines } from "./Lines";
import { billTitle, explain, headerOf, lineFlags, patchBody, readyState, splitChecks, STATUS, type Header } from "./logic";
import { PageViewer } from "./PageViewer";
import { MAX_PAGES } from "./scanRules";
import type { Bill, Check, Column, Line } from "./types";

const POLL_MS = 3_000;
/// A reading not finished after this long may be started again (the server allows it).
const STALE_READ_MS = 5 * 60 * 1000;

export function Review({ id, onBack, onOpen }: { id: string; onBack: () => void; onOpen: (id: string) => void }) {
  const s = useSession();
  const online = useOnline();
  const path = s.ws(`/purchases/bills/${encodeURIComponent(id)}`);
  const [bill, setBill] = useState<Bill | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [h, setH] = useState<Header | null>(null);
  const [lines, setLines] = useState<Line[]>([]);
  const [columns, setColumns] = useState<Column[]>([]);
  const [notes, setNotes] = useState<string[]>([]);
  const [ticked, setTicked] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<{ text: string; reload: boolean } | null>(null);
  const [said, setSaid] = useState("");
  const [discarding, setDiscarding] = useState(false);

  const reset = useCallback((b: Bill) => {
    setBill(b);
    setH(headerOf(b));
    setLines(b.lines);
    setColumns(b.columns);
    setNotes([]);
    setTicked(false);
  }, []);

  const load = useCallback(async () => {
    try {
      const b = await bridge.api<Bill>("GET", path);
      reset(b);
      setLoadError(null);
      setError(null);
    } catch (e) {
      setLoadError(explain(e).text);
    }
  }, [path, reset]);
  useEffect(() => void load(), [load]);

  // While it is being read: ask again every few seconds, and stop as soon as it is done.
  const reading = bill?.status === "reading";
  useEffect(() => {
    if (!reading) return;
    let live = true;
    const t = setInterval(() => {
      bridge.api<Bill>("GET", path).then((b) => {
        if (!live || b.status === "reading") return;
        reset(b);
        setSaid(b.status === "read_failed" ? "The bill could not be read." : "The bill has been read. Check it.");
      }, () => undefined);
    }, POLL_MS);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [reading, path, reset]);

  // A reading that has taken over five minutes: offer to start it again.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!reading) return;
    const t = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(t);
  }, [reading]);
  const stuck = reading && !!bill?.can.read && bill.read.started_at != null && now - bill.read.started_at > STALE_READ_MS;

  const body = bill && h ? patchBody(bill, h, lines, columns) : null;
  const dirty = !!body;

  // Leaving with unsaved changes asks first.
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  useEffect(() => {
    const warn = (e: BeforeUnloadEvent) => {
      if (dirtyRef.current) e.preventDefault();
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, []);
  const leave = (then: () => void) => {
    if (dirty && !window.confirm("Leave this bill? Your changes are not saved.")) return;
    then();
  };

  async function run(label: string, f: () => Promise<Bill>, done?: string) {
    setBusy(label);
    setError(null);
    try {
      const b = await f();
      reset(b);
      if (done) setSaid(done);
    } catch (e) {
      setError(explain(e));
    } finally {
      setBusy(null);
    }
  }

  const save = () => {
    const b = bill && h ? patchBody(bill, h, lines, columns) : null;
    if (b) return run("Saving", () => bridge.api<Bill>("PATCH", path, b), "Saved.");
  };
  const act = (action: "ready" | "reopen" | "read" | "discard", extra: Record<string, unknown> = {}, done?: string) =>
    bill && run(action === "read" ? "Starting to read" : action === "ready" ? "Marking ready" : action === "reopen" ? "Reopening" : "Discarding",
      () => bridge.api<Bill>("POST", `${path}/${action}`, { version: bill.version, ...extra }), done);

  if (loadError && !bill) {
    return (
      <div className="page pb-screen">
        <PageHeader title="Supplier bill" actions={<Button icon="back" onClick={onBack}>Back to bills</Button>} />
        <Banner tone="danger" title="Could not open the bill" action={<Button size="sm" icon="refresh" onClick={() => void load()}>Try again</Button>}>{loadError}</Banner>
      </div>
    );
  }
  if (!bill || !h) return <Loading label="Opening the bill" />;

  const [statusLabel, statusTone] = STATUS[bill.status];
  const editable = bill.can.edit && !busy && online;
  const { blocks, warns } = splitChecks(bill.checks);
  const ready = readyState(bill, ticked, dirty);
  const flags = lineFlags(bill.checks);
  const set = (p: Partial<Header>) => setH((x) => (x ? { ...x, ...p } : x));

  return (
    <div className="page pb-screen pb-review-page">
      <PageHeader
        title={billTitle(bill)}
        subtitle={[bill.company?.name ?? "Company not found yet", bill.bill_date ? dmy(bill.bill_date) : null, bill.total != null ? `₹${rupees(bill.total)}` : null].filter(Boolean).join(" · ")}
        actions={<Button icon="back" onClick={() => leave(onBack)}>Back to bills</Button>}
      />
      <div className="badge-stack pb-status">
        <Badge tone={statusTone}>{statusLabel}</Badge>
        <Badge tone="neutral">{bill.kind === "goods" ? "Goods" : "Expense"}</Badge>
        {bill.from_qr ? <Badge tone="info"><Icon name="qr-code" size={16} /> QR code read (not signature-checked)</Badge> : null}
        {bill.offline ? <Badge tone="info">Scanned offline{bill.written_at ? ` on ${dmy(bill.written_at)}` : ""}</Badge> : null}
        <span className="cell-sub">Scanned by {bill.created_by.name ?? "someone"}, {formatDateTime(bill.created_at)}</span>
      </div>

      {!online ? <Banner tone="warning" title="No connection">Changes to a bill can be saved only while Vahikosha is reachable.</Banner> : null}
      {error ? (
        <Banner tone={error.reload ? "warning" : "danger"} title={error.reload ? "Not saved" : "Could not do that"}
          action={error.reload ? <Button size="sm" icon="refresh" onClick={() => void load()}>Reload the bill</Button> : undefined}>{error.text}</Banner>
      ) : null}
      {bill.status === "read_failed" ? (
        <Banner tone="danger" title="The bill could not be read" action={bill.can.read ? <Button size="sm" icon="refresh" busy={busy === "Starting to read"} disabled={!online} onClick={() => void act("read", {}, "Reading again.")}>Read again</Button> : undefined}>
          {bill.read.error ?? "Reading did not finish."} {bill.can.edit ? "You can also type the bill in below." : ""}
        </Banner>
      ) : null}
      {bill.status === "ready" ? (
        <Banner tone="success" title="Ready to push to Tally">
          Marked ready by {bill.ready?.by.name ?? "someone"}{bill.ready ? `, ${formatDateTime(bill.ready.at)}` : ""}. Pushing to Tally comes in a later update; nothing has been written to Tally.{bill.can.reopen ? " Reopen it to change anything." : ""}
        </Banner>
      ) : null}
      {bill.status === "discarded" ? (
        <Banner tone="info" title="Discarded">
          By {bill.discarded?.by.name ?? "someone"}{bill.discarded ? `, ${formatDateTime(bill.discarded.at)}` : ""}{bill.discarded?.reason ? `: ${bill.discarded.reason}` : ""}. Kept in history.
        </Banner>
      ) : null}
      {bill.status === "to_check" && blocks.length ? (
        <Banner tone="danger" title="Must be fixed before it can be marked ready">
          <ul className="reason-list pb-top-blocks">
            {blocks.map((c, i) => (
              <li key={`${c.code}-${i}`}>
                {c.message}
                {c.code === "duplicate" && c.other_bill_id ? <> <Button size="sm" variant="ghost" onClick={() => leave(() => onOpen(c.other_bill_id!))}>Open the other bill</Button></> : null}
              </li>
            ))}
          </ul>
        </Banner>
      ) : null}
      {notes.length ? (
        <Banner tone="warning" title="Check these after changing a column" action={<Button size="sm" variant="ghost" onClick={() => setNotes([])}>Close</Button>}>
          <ul className="reason-list">{notes.map((n, i) => <li key={i}>{n}</li>)}</ul>
        </Banner>
      ) : null}

      {reading ? (
        <div className="pb-review"><div className="pb-top">
          <div className="pb-left"><PageViewer files={bill.files} /></div>
          <div className="pb-a-bill"><Card title="Reading the bill…">
            <div className="stack-sm" role="status">
              <Loading label="Reading the bill" />
              <p className="muted">This usually takes under a minute. You can leave this screen: the bill moves to To check when it is done.</p>
              {bill.read.started_by?.name ? <p className="cell-sub">Started by {bill.read.started_by.name}{bill.read.started_at ? `, ${formatDateTime(bill.read.started_at)}` : ""}.</p> : null}
            </div>
            {stuck ? (
              <div className="stack-sm">
                <p>This reading has taken more than five minutes. You can start it again.</p>
                <div><Button size="sm" icon="refresh" busy={busy === "Starting to read"} disabled={!online || !!busy} onClick={() => void act("read", {}, "Reading again.")}>Read again</Button></div>
              </div>
            ) : null}
          </Card></div>
        </div></div>
      ) : (
        <div className="pb-review">
          {/* PC: pages beside the bill and its totals, then the lines across the full width.
              Narrower screens: one column, the lines before the totals. */}
          <div className="pb-top">
            <div className="pb-left">
              <PageViewer files={bill.files} />
              {bill.can.add_pages && online ? <AddPage bill={bill} onAdded={() => void load()} /> : null}
            </div>
            <div className="pb-a-bill">
              <Card title="Bill">
                <BillHeader bill={bill} h={h} set={set} editable={editable}
                  onCompany={(ws) => {
                    set({ workspace_id: ws });
                    if (!bill || !h) return;
                    const b = patchBody(bill, { ...h, workspace_id: ws }, lines, columns);
                    if (b) void run("Saving", () => bridge.api<Bill>("PATCH", path, b), "Company saved. The supplier ledger and stock items are looked for in it.");
                  }} />
              </Card>
            </div>
            <div className="pb-a-totals">
              <Card title="Totals">
                <Totals bill={bill} h={h} lines={lines} set={set} editable={editable} />
              </Card>
            </div>
          </div>
          <div className="pb-a-lines">
            <Card title={`Lines (${lines.length})`}>
              <Lines kind={h.kind} lines={lines} columns={columns} ws={h.workspace_id} editable={editable} flags={flags}
                onChange={(l, c, n) => {
                  setLines(l);
                  if (c) setColumns(c);
                  if (n?.length) setNotes(n);
                }} />
            </Card>
          </div>
          <div className="pb-a-checks stack">
            <Checks bill={bill} blocks={blocks} warns={warns} dirty={dirty} onOpen={(other) => leave(() => onOpen(other))} />
            {warns.length && bill.can.ready && bill.status === "to_check" ? (
              bill.checked ? (
                <p className="cell-sub"><Icon name="approve" size={16} /> Checked by {bill.checked.by.name ?? "someone"}, {formatDateTime(bill.checked.at)}.</p>
              ) : (
                <label className="check pb-tick">
                  <input type="checkbox" checked={ticked} onChange={(e) => setTicked(e.target.checked)} disabled={!!busy} />
                  <span>I checked this bill against its pages, including the amber items.</span>
                </label>
              )
            ) : null}
          </div>
        </div>
      )}

      {!reading ? (
        <div className="save-bar pb-actions">
          <span className="cell-sub pb-actions-note">
            {busy ? `${busy}…` : dirty ? "Unsaved changes." : ready.why ?? (bill.status === "to_check" && !blocks.length ? "Nothing in red. Mark it ready when it is right." : "")}
          </span>
          <div className="filters">
            {bill.can.discard ? <Button variant="danger" icon="delete" disabled={!!busy || !online} onClick={() => setDiscarding(true)}>Discard</Button> : null}
            {bill.can.read && bill.files.length && bill.status !== "read_failed" ? (
              <Button icon="refresh" disabled={!!busy || !online} onClick={() => {
                if (!window.confirm(`Read the pages again? What is on the bill now${dirty ? ", and your unsaved changes," : ""} is replaced by the new reading.`)) return;
                void act("read", {}, "Reading again.");
              }}>Read again</Button>
            ) : null}
            {bill.can.reopen ? <Button icon="edit" busy={busy === "Reopening"} disabled={!!busy || !online} onClick={() => void act("reopen", {}, "Reopened. It is back in To check.")}>Reopen</Button> : null}
            {bill.can.edit ? <Button icon="approve" busy={busy === "Saving"} disabled={!!busy || !online} onClick={() => (dirty ? void save() : setSaid("Nothing to save."))}>Save</Button> : null}
            {bill.can.ready ? (
              <Button variant="primary" icon="approve" busy={busy === "Marking ready"} disabled={!ready.ok || !!busy || !online}
                onClick={() => void act("ready", ticked ? { checked: true } : {}, "Marked ready.")}>Mark ready</Button>
            ) : null}
          </div>
        </div>
      ) : null}
      <p className="sr-only" role="status" aria-live="polite">{said}</p>
      {discarding ? (
        <DiscardDialog onClose={() => setDiscarding(false)} onDiscard={async (reason) => {
          await act("discard", { reason }, "Discarded.");
          setDiscarding(false);
        }} />
      ) : null}
    </div>
  );
}

function Checks({ bill, blocks, warns, dirty, onOpen }: { bill: Bill; blocks: Check[]; warns: Check[]; dirty: boolean; onOpen: (id: string) => void }) {
  if (!blocks.length && !warns.length) {
    return <Banner tone="success" title="All checks pass">{dirty ? "As last saved. Save to check your changes." : "The totals, GST and Tally names agree."}</Banner>;
  }
  return (
    <section className="card pb-checks" aria-labelledby="pb-checks-title">
      <header className="card-header">
        <h2 className="card-title" id="pb-checks-title">Checks</h2>
        <span className="cell-sub">{dirty ? "As last saved. Save to check your changes." : null}</span>
      </header>
      {blocks.length ? (
        <>
          <p className="pb-check-head pb-check-block"><Icon name="status-danger" size={16} /> Must be fixed before it can be marked ready</p>
          <ul className="plain-list pb-check-list">
            {blocks.map((c, i) => (
              <li key={`${c.code}-${i}`} className="pb-check pb-check-block">
                <span>{c.message}</span>
                {c.code === "duplicate" && c.other_bill_id ? <Button size="sm" variant="ghost" onClick={() => onOpen(c.other_bill_id!)}>Open the other bill</Button> : null}
              </li>
            ))}
          </ul>
        </>
      ) : null}
      {warns.length ? (
        <>
          <p className="pb-check-head pb-check-warn"><Icon name="status-warning" size={16} /> Check against the bill{bill.can.ready && bill.status === "to_check" && !bill.checked ? ", then tick \"I checked\"" : ""}</p>
          <ul className="plain-list pb-check-list">
            {warns.map((c, i) => <li key={`${c.code}-${i}`} className="pb-check pb-check-warn"><span>{c.message}</span></li>)}
          </ul>
        </>
      ) : null}
    </section>
  );
}

function DiscardDialog({ onClose, onDiscard }: { onClose: () => void; onDiscard: (reason: string) => Promise<void> }) {
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const go = async () => {
    if (!reason.trim()) return;
    setBusy(true);
    await onDiscard(reason.trim());
    setBusy(false);
  };
  return (
    <Dialog open size="sm" title="Discard this bill?" onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Keep it</Button><Button variant="danger" busy={busy} disabled={!reason.trim()} onClick={() => void go()}>Discard bill</Button></>}>
      <div className="form">
        <p>The bill leaves the lists and is kept in history with your name, the time and your reason. Nothing in Tally changes.</p>
        <Field label="Why" required hint="For example: scanned twice, not our bill.">
          {(p) => <TextInput {...p} value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), void go())} />}
        </Field>
      </div>
    </Dialog>
  );
}

/** Add one more page (a photo or PDF) to a bill waiting to be checked. */
function AddPage({ bill, onAdded }: { bill: Bill; onAdded: () => void }) {
  const s = useSession();
  const input = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const full = bill.files.length >= MAX_PAGES;
  async function chosen(f: File | undefined) {
    if (!f) return;
    setError(null);
    setBusy(true);
    try {
      const p = await prepareFile(f, DEFAULT_LIMITS, browserPainter(), BILL_PAGE_MAX_SIDE);
      await uploadFile(s.workspaceId, "purchase_bill", bill.id, p, newClientId(), null);
      onAdded();
    } catch (e) {
      setError(e instanceof PrepareError ? e.message : explainFile(e, "add"));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="stack-sm">
      <div className="filters">
        <Button size="sm" icon="add" busy={busy} disabled={full} onClick={() => input.current?.click()}>Add a page</Button>
        <Button size="sm" icon="camera" className="pb-camera" busy={busy} disabled={full} onClick={() => camera.current?.click()}>Take photo</Button>
        <input ref={input} type="file" accept="image/*,application/pdf" hidden tabIndex={-1} aria-hidden onChange={(e) => (void chosen(e.target.files?.[0]), (e.target.value = ""))} />
        <input ref={camera} type="file" accept="image/*" capture="environment" hidden tabIndex={-1} aria-hidden onChange={(e) => (void chosen(e.target.files?.[0]), (e.target.value = ""))} />
      </div>
      {error ? <p className="field-error" role="alert">{error}</p> : null}
      <p className="cell-sub">A page added after reading is read only when you press Read again.</p>
    </div>
  );
}

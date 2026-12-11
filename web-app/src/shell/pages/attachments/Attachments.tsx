// Files on one thing: photos and bill copies, kept in Vahikosha and never written into Tally.
// Thumbnails come through the sign-in as object URLs, given back when the screen closes. Photos
// are shrunk and saved again as JPEG in the browser (which leaves GPS behind) before sending,
// with an ID made here so a resend after a dropped connection stores one file. Only people the
// server allows (can_remove: Owner, Admin, Accountant) remove a file, with a reason; a removed
// file stays in history and they can show it again with "Show removed".

import { useEffect, useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { Badge, Banner, Button, Card, Dialog, Field, Icon, Loading, TextInput, formatDateTime } from "../../../ui/kit";
import { dmy } from "../../../ui/money";
import { useSession } from "../../session";
import { useOnline } from "../dispatch/shared";
import { checkChosen, formatBytes, newClientId, prepareFile, PrepareError, type Prepared } from "./image";
import {
  MAX_CAPTION, MAX_REASON, PREPARING, addOutcome, addState, addedText, countLabel, focusAfterRemove, isPreparing, rowCanRemove, explain, fileFacts, isImage, isPdf, limitsOf, removedText, sentence, stepImage,
  type Attachment, type RemovedResend, type TargetKind,
} from "./logic";
import { openPdf, uploadFile, useAttachments, useFileUrls } from "./useAttachments";
import "./attachments.css";

type Props = {
  kind: TargetKind;
  targetId: string;
  /** The business the thing belongs to (a visit or a document part of another company); default the open one. */
  ws?: string;
  title?: string;
  /** "card": its own card; "plain": a section inside something else (a dialog, a card). */
  frame?: "card" | "plain";
  /** Visits: photos only ("Add photo"); elsewhere photos or PDFs. */
  photosOnly?: boolean;
  /** Told the number of active files after each load, for a badge elsewhere on the page. */
  onCount?: (n: number) => void;
  /** Shown when there are no files and this person may add one. */
  emptyText?: string;
};

export function Attachments({ kind, targetId, ws: wsIn, title = "Files", frame = "plain", photosOnly, onCount, emptyText }: Props) {
  const s = useSession();
  const ws = wsIn ?? s.workspaceId;
  const online = useOnline();
  const [showRemoved, setShowRemoved] = useState(false);
  const list = useAttachments(ws, kind, targetId, showRemoved);
  const urls = useFileUrls(ws);
  const [viewing, setViewing] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Attachment | null>(null);
  const [adding, setAdding] = useState<File | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  const [opening, setOpening] = useState<string | null>(null);
  const pickRef = useRef<HTMLInputElement>(null);
  const cameraRef = useRef<HTMLInputElement>(null);
  const headId = useId();
  const rootId = useId();
  /** Put focus on a tile (by file ID) or, with null, on the Add button, once dialogs have closed. */
  const focusLater = (id: string | null) => {
    window.setTimeout(() => {
      const root = `[data-att-root="${rootId}"]`;
      const el = (id ? document.querySelector<HTMLElement>(`${root} .att-thumb[data-att-id="${id.replace(/"/g, "")}"]`) : null)
        ?? document.querySelector<HTMLElement>(`${root}.att-actions button:not([disabled])`)
        ?? document.querySelector<HTMLElement>(`${root} .att-thumb`);
      el?.focus();
    }, 120);
  };

  const d = list.data;
  const shown = d?.attachments ?? [];
  const add = addState(d, online);
  const limits = limitsOf(d);

  useEffect(() => {
    if (d) onCount?.(d.active_count);
  }, [d?.active_count]); // eslint-disable-line react-hooks/exhaustive-deps
  // Give back the URLs of files no longer listed.
  useEffect(() => {
    if (d) urls.keepOnly(d.attachments.map((a) => a.id));
  }, [d]); // eslint-disable-line react-hooks/exhaustive-deps

  // Someone without attachments.view in this business: nothing to show, nothing to ask.
  if (ws === s.workspaceId && !s.can("attachments", "view")) return null;
  if (list.denied && !d) return null;

  function chosen(f: File | undefined) {
    setNotice(null);
    if (!f) return;
    const problem = checkChosen(f, limits, d?.active_count ?? 0);
    if (problem) return setNotice(problem);
    if (photosOnly && !f.type.startsWith("image/")) return setNotice("Choose a photo.");
    setAdding(f);
  }

  async function openFile(a: Attachment) {
    setNotice(null);
    if (isImage(a)) return setViewing(a.id);
    setOpening(a.id);
    try {
      await openPdf(ws, a);
    } catch (e) {
      setNotice(explain(e, "open"));
    } finally {
      setOpening(null);
    }
  }

  const accept = photosOnly ? "image/*" : "image/*,application/pdf";
  const actions = add.hidden ? null : (
    <div className="att-actions" data-att-root={rootId}>
      <Button size="sm" icon={photosOnly ? "photo" : "attachment"} disabled={!!add.reason} onClick={() => pickRef.current?.click()}>
        {photosOnly ? "Add photo" : "Add file"}
      </Button>
      <Button size="sm" icon="camera" className="att-camera" disabled={!!add.reason} onClick={() => cameraRef.current?.click()}>Take photo</Button>
      <input ref={pickRef} type="file" accept={accept} hidden tabIndex={-1} aria-hidden onChange={(e) => (chosen(e.target.files?.[0]), (e.target.value = ""))} />
      <input ref={cameraRef} type="file" accept="image/*" capture="environment" hidden tabIndex={-1} aria-hidden onChange={(e) => (chosen(e.target.files?.[0]), (e.target.value = ""))} />
    </div>
  );

  const body = (
    <div className="att" data-att-root={rootId}>
      {d?.can_remove ? (
        <label className="check att-show-removed">
          <input type="checkbox" checked={showRemoved} onChange={(e) => setShowRemoved(e.target.checked)} />
          <span>Show removed</span>
        </label>
      ) : null}
      {add.reason ? <p className="cell-sub att-note"><Icon name={online ? "status-info" : "offline"} size={16} /> {add.reason}</p> : null}
      {notice ? <Banner tone="warning">{notice}</Banner> : null}
      {list.error && d ? (
        <Banner tone="warning" title="Could not refresh the files" action={<Button size="sm" icon="refresh" busy={list.loading} onClick={() => void list.reload()}>Try again</Button>}>
          Showing them as last loaded. {list.error}
        </Banner>
      ) : null}
      {!d ? (
        list.error ? (
          <Banner tone="danger" title="Could not load the files" action={<Button size="sm" icon="refresh" busy={list.loading} onClick={() => void list.reload()}>Try again</Button>}>{list.error}</Banner>
        ) : <Loading label="Loading files" />
      ) : shown.length === 0 ? (
        <p className="muted att-empty">{showRemoved ? "No files, removed or not." : (d.can_add ? emptyText ?? (photosOnly ? "No photos yet." : "No files yet. Add a photo of a bill, cheque or slip, or a PDF.") : photosOnly ? "No photos." : "No files.")}</p>
      ) : (
        <ul className="att-grid" aria-label={title}>
          {shown.map((a) => (
            <li key={a.id} className={`att-tile${a.status === "removed" ? " att-removed" : ""}`}>
              <button type="button" className="att-thumb" data-att-id={a.id} onClick={() => void openFile(a)} disabled={opening === a.id} aria-busy={opening === a.id || undefined}
                aria-label={`${isPdf(a) ? "Open PDF" : "View photo"} ${a.caption || a.file_name}${a.status === "removed" ? " (removed)" : ""}`}>
                <Thumb a={a} urlFor={urls.urlFor} />
              </button>
              <div className="att-meta">
                <span className="att-name" title={a.file_name}>{a.caption || a.file_name}</span>
                <span className="cell-sub">{isPdf(a) ? "PDF" : "Photo"} · {formatBytes(a.size_bytes)}</span>
                {a.status === "removed" ? <Badge tone="danger">Removed</Badge> : a.offline ? <Badge tone="info">Taken offline</Badge> : null}
              </div>
            </li>
          ))}
        </ul>
      )}
      <p className="sr-only" role="status" aria-live="polite">{said}</p>
    </div>
  );

  const view = viewing ? shown.find((a) => a.id === viewing) ?? null : null;
  // The dialogs go to <body>: this component often sits inside another dialog (a money entry, a
  // visit). The kit Dialog ignores events from dialogs opened inside it (ownEvent), so Escape
  // closes only the top one.
  const dialogs = typeof document === "undefined" ? null : createPortal(
    <div className="att-layer">
      {adding ? (
        <AddDialog file={adding} ws={ws} kind={kind} targetId={targetId} photosOnly={photosOnly} limits={limits}
          onClose={() => setAdding(null)}
          onDone={(a, how) => {
            setAdding(null);
            // A resend of a file someone else removed meanwhile: done, nothing new was stored.
            if (how === "removed") setNotice("This file was already removed.");
            // The same bytes are already on this thing: the server kept the one it has (and its caption).
            else if (how === "already_attached") setNotice("This file is already attached.");
            else setSaid(`${"mime" in a && isPdf(a) ? "PDF" : "Photo"} attached.`);
            void list.reload();
          }} />
      ) : null}
      {view ? (
        <Viewer a={view} all={shown} urlFor={urls.urlFor} canRemove={rowCanRemove(view, d) && online}
          onStep={(id) => setViewing(id)} onClose={() => setViewing(null)} onRemove={() => setRemoving(view)} />
      ) : null}
      {removing ? (
        <RemoveDialog a={removing} onClose={() => setRemoving(null)}
          onRemove={async (reason) => {
            const before = shown.map((a) => a.id);
            const after = await list.remove(removing.id, reason);
            setRemoving(null);
            setViewing(null);
            setSaid(`${removing.file_name} removed. It stays in history.`);
            focusLater(focusAfterRemove(before, removing.id, (after?.attachments ?? []).map((a) => a.id)));
          }} />
      ) : null}
    </div>,
    document.body,
  );

  const count = d ? d.active_count : null;
  if (frame === "card") {
    return (
      <Card title={count ? `${title} (${count})` : title} actions={actions} className="att-card">
        {body}
        {dialogs}
      </Card>
    );
  }
  return (
    <section className="att-section" aria-labelledby={headId}>
      <div className="toolbar att-head">
        <h3 id={headId} className="section-title att-title">{title}{count ? <span className="tab-count">{count}</span> : null}</h3>
        {actions}
      </div>
      {body}
      {dialogs}
    </section>
  );
}

/** A photo's thumbnail (fetched with the sign-in), or a PDF / missing-file icon. */
function Thumb({ a, urlFor }: { a: Attachment; urlFor: (a: Attachment) => Promise<string> }) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState<false | "preparing" | "error">(false);
  useEffect(() => {
    if (!isImage(a)) return;
    let live = true;
    setFailed(false);
    urlFor(a).then((u) => live && setUrl(u), (e) => live && setFailed(isPreparing(e) ? "preparing" : "error"));
    return () => {
      live = false;
    };
  }, [a.id]); // eslint-disable-line react-hooks/exhaustive-deps
  if (isPdf(a)) return <span className="att-icon"><Icon name="sales-invoice" size={32} /><span className="att-icon-label">PDF</span></span>;
  if (failed === "preparing") return <span className="att-icon" title={PREPARING}><Icon name="sync-pending" size={24} /><span className="att-icon-label">Being prepared</span></span>;
  if (failed) return <span className="att-icon"><Icon name="stale-data" size={24} /><span className="att-icon-label">Not loaded</span></span>;
  if (!url) return <span className="att-icon att-loading" aria-hidden><span className="spinner" /></span>;
  return <img src={url} alt="" decoding="async" />;
}

// ---------- adding ----------

function AddDialog({ file, ws, kind, targetId, photosOnly, limits, onClose, onDone }: {
  file: File; ws: string; kind: TargetKind; targetId: string; photosOnly?: boolean; limits: ReturnType<typeof limitsOf>;
  onClose: () => void; onDone: (a: Attachment | RemovedResend, how: ReturnType<typeof addOutcome>) => void;
}) {
  // Made once per chosen file: pressing Try again sends the same ID, so the server keeps one file.
  const [clientId] = useState(newClientId);
  const [prepared, setPrepared] = useState<Prepared | null>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [caption, setCaption] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [fatal, setFatal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [tried, setTried] = useState(false);

  useEffect(() => {
    let live = true;
    let made: string | null = null;
    prepareFile(file, limits).then(
      (p) => {
        if (!live) return;
        setPrepared(p);
        if (p.mime.startsWith("image/")) {
          made = URL.createObjectURL(p.blob);
          setPreview(made);
        }
      },
      (e) => {
        if (!live) return;
        setFatal(true);
        setError(e instanceof PrepareError ? e.message : "This file could not be made ready to send. Choose it again.");
      },
    );
    return () => {
      live = false;
      if (made) URL.revokeObjectURL(made);
    };
  }, [file]); // eslint-disable-line react-hooks/exhaustive-deps

  const firstSent = useRef<number | null>(null);
  async function send() {
    if (!prepared) return;
    setBusy(true);
    setError(null);
    firstSent.current ??= Date.now();
    try {
      const out = await uploadFile(ws, kind, targetId, prepared, clientId, caption.trim() || null);
      onDone(out, addOutcome(out, clientId, firstSent.current));
    } catch (e) {
      setTried(true);
      setError(explain(e, "add"));
    } finally {
      setBusy(false);
    }
  }

  const photo = prepared?.mime.startsWith("image/");
  return (
    <Dialog open title={photosOnly || photo ? "Add photo" : "Add file"} onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>{fatal ? "Close" : "Cancel"}</Button>
          {!fatal ? <Button variant="primary" icon={tried ? "refresh" : "upload"} busy={busy} disabled={!prepared} onClick={() => void send()}>{tried ? "Try again" : "Attach"}</Button> : null}
        </>
      }>
      <div className="form">
        {error ? <Banner tone={fatal ? "danger" : "warning"} title={fatal ? "Cannot attach this file" : "Not attached yet"}>{error}</Banner> : null}
        {!prepared && !fatal ? <Loading label={file.type.startsWith("image/") ? "Getting the photo ready" : "Reading the file"} /> : null}
        {prepared ? (
          <div className="att-preview">
            {preview ? <img src={preview} alt="The photo to attach" /> : <span className="att-icon"><Icon name="sales-invoice" size={48} /><span className="att-icon-label">PDF</span></span>}
            <p className="cell-sub">
              {prepared.name} · {formatBytes(prepared.blob.size)}
              {prepared.width ? ` · ${prepared.width} × ${prepared.height}` : ""}
            </p>
            {photo ? <p className="cell-sub">Made smaller for sending. Location and camera details are taken out.</p> : null}
          </div>
        ) : null}
        {!fatal ? (
          <Field label="Caption" hint="Optional. For example: cheque front, signed delivery copy.">
            {(p) => <TextInput {...p} value={caption} maxLength={MAX_CAPTION} onChange={(e) => setCaption(e.target.value)} onKeyDown={(e) => e.key === "Enter" && prepared && !busy && (e.preventDefault(), void send())} />}
          </Field>
        ) : null}
      </div>
    </Dialog>
  );
}

// ---------- viewing ----------

function Viewer({ a, all, urlFor, canRemove, onStep, onClose, onRemove }: {
  a: Attachment; all: Attachment[]; urlFor: (a: Attachment) => Promise<string>; canRemove: boolean;
  onStep: (id: string) => void; onClose: () => void; onRemove: () => void;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    let live = true;
    setUrl(null);
    setError(null);
    urlFor(a).then((u) => live && setUrl(u), (e) => live && setError(explain(e, "open")));
    return () => {
      live = false;
    };
  }, [a.id, tries]); // eslint-disable-line react-hooks/exhaustive-deps
  const prev = stepImage(all, a.id, -1);
  const next = stepImage(all, a.id, 1);
  /** Left and Right step through the photos, on the viewer itself (not while typing). */
  const keys = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || e.altKey || e.ctrlKey || e.metaKey) return;
    const to = e.key === "ArrowLeft" ? prev : e.key === "ArrowRight" ? next : null;
    if (!to) return;
    e.preventDefault();
    onStep(to);
  };

  const pos = all.filter(isImage).findIndex((x) => x.id === a.id) + 1;
  const total = all.filter(isImage).length;
  return (
    <div className="att-viewer" onKeyDown={keys}>
      <Dialog open size="lg" title={a.caption || a.file_name} onClose={onClose}
        footer={
          <>
            {prev ? <Button icon="back" onClick={() => onStep(prev)} aria-label="Previous photo">Previous</Button> : null}
            {next ? <Button icon="forward" onClick={() => onStep(next)} aria-label="Next photo">Next</Button> : null}
            <span className="att-spacer" />
            {canRemove && a.status === "active" ? <Button variant="danger" icon="delete" onClick={onRemove}>Remove</Button> : null}
            <Button variant="ghost" onClick={onClose}>Close</Button>
          </>
        }>
        <div className="form">
          {a.status === "removed" ? <Banner tone="warning" title="Removed">{removedText(a, formatDateTime)}. Kept in history; only people who can remove files see it.</Banner> : null}
          <div className="att-stage">
            {error === PREPARING ? (
              <Banner tone="info" action={<Button size="sm" icon="refresh" onClick={() => setTries((n) => n + 1)}>Try again</Button>}>{error}</Banner>
            ) : error ? <Banner tone="danger">{error}</Banner> : url ? <img src={url} alt={a.caption || a.file_name} /> : <Loading label="Opening photo" />}
          </div>
          <p className="cell-sub">
            {total > 1 ? `${pos} of ${total} · ` : ""}{a.file_name} · {fileFacts(a)}
          </p>
          <p className="cell-sub">{addedText(a, formatDateTime, dmy)}</p>
        </div>
      </Dialog>
    </div>
  );
}

// ---------- removing ----------

function RemoveDialog({ a, onClose, onRemove }: { a: Attachment; onClose: () => void; onRemove: (reason: string) => Promise<void> }) {
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function go() {
    if (!reason.trim()) return setError("Say why the file is removed.");
    setBusy(true);
    setError(null);
    try {
      await onRemove(reason);
    } catch (e) {
      setError(explain(e, "remove"));
      setBusy(false);
    }
  }
  return (
    <Dialog open size="sm" title={`Remove ${a.caption || a.file_name}?`} onClose={onClose}
      footer={<><Button variant="ghost" onClick={onClose}>Keep it</Button><Button variant="danger" busy={busy} disabled={!reason.trim()} onClick={() => void go()}>Remove file</Button></>}>
      <div className="form">
        {error ? <Banner tone="danger" title="Not removed">{sentence(error)}</Banner> : null}
        <p>The file is hidden from everyone else and kept in history with your name, the time and your reason. It is never deleted.</p>
        <Field label="Why" required>
          {(p) => <TextInput {...p} value={reason} maxLength={MAX_REASON} onChange={(e) => setReason(e.target.value)} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), void go())} />}
        </Field>
      </div>
    </Dialog>
  );
}

/** "2 files" chip for a page header; nothing for none or when the count is not shown. */
export function FilesBadge({ count, noun = "file" }: { count: number | null | undefined; noun?: "file" | "photo" }) {
  const text = countLabel(count, noun);
  if (!text) return null;
  return <Badge><Icon name={noun === "photo" ? "photo" : "attachment"} size={16} /> {text}</Badge>;
}


// The pages of a supplier bill before they are sent: taken with the phone's camera (one after
// another), or dropped / chosen on a PC (photos or PDFs). Each page is shrunk and saved again as
// JPEG on this device (no location goes with it) and gets its own ID, kept on every resend. Pages
// can be put in order or removed before sending. No session needed, so the offline desk uses it too.

import { useEffect, useRef, useState, type DragEvent } from "react";
import { Badge, Button, Icon } from "../../../ui/kit";
import { BILL_PAGE_MAX_SIDE, DEFAULT_LIMITS, browserPainter, formatBytes, kindOf, newClientId, prepareFile, PrepareError, type Prepared } from "../attachments/image";
import { movePage, pageProblem, MAX_PAGES } from "./scanRules";

export type Page = { id: string; prepared: Prepared; from: "camera" | "upload" };

export function PagePicker({ pages, onChange, photosOnly, disabled, sent }: {
  pages: Page[];
  onChange: (next: Page[]) => void;
  /** Offline: photos only (a PDF waits for a connection). */
  photosOnly?: boolean;
  disabled?: boolean;
  /** Pages already on the server (shown as sent; not removed any more). */
  sent?: ReadonlySet<string>;
}) {
  const camera = useRef<HTMLInputElement>(null);
  const pick = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [problems, setProblems] = useState<string[]>([]);
  const [over, setOver] = useState(false);
  const [said, setSaid] = useState("");
  const latest = useRef(pages);
  latest.current = pages;

  async function add(files: File[], from: Page["from"]) {
    if (!files.length) return;
    setBusy(true);
    const errs: string[] = [];
    const added: Page[] = [];
    for (const f of files) {
      const problem = pageProblem({ type: f.type, name: f.name, size: f.size }, latest.current.length + added.length, !!photosOnly);
      if (problem) {
        errs.push(`${f.name || "This file"}: ${problem}`);
        continue;
      }
      try {
        const prepared = await prepareFile(f, DEFAULT_LIMITS, browserPainter(), BILL_PAGE_MAX_SIDE);
        added.push({ id: newClientId(), prepared, from });
      } catch (e) {
        errs.push(`${f.name || "This file"}: ${e instanceof PrepareError ? e.message : "it could not be made ready. Try again."}`);
      }
    }
    setBusy(false);
    setProblems(errs);
    if (added.length) {
      onChange([...latest.current, ...added]);
      setSaid(`${added.length} page${added.length === 1 ? "" : "s"} added. ${latest.current.length + added.length} in all.`);
    }
  }

  const drop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setOver(false);
    if (!disabled) void add([...e.dataTransfer.files], "upload");
  };
  const full = pages.length >= MAX_PAGES;
  const accept = photosOnly ? "image/*" : "image/*,application/pdf";

  return (
    <div className="pb-picker">
      <div className={`pb-drop${over ? " pb-drop-over" : ""}`} onDragOver={(e) => (e.preventDefault(), !disabled && setOver(true))} onDragLeave={() => setOver(false)} onDrop={drop}>
        <div className="pb-drop-actions">
          <Button variant="primary" icon="camera" className="pb-camera" busy={busy} disabled={disabled || full} onClick={() => camera.current?.click()}>
            {pages.length ? "Take next page" : "Take photo of the bill"}
          </Button>
          <Button icon="upload" busy={busy} disabled={disabled || full} onClick={() => pick.current?.click()}>
            {photosOnly ? "Choose photos" : "Choose photos or PDF"}
          </Button>
        </div>
        <p className="cell-sub pb-drop-hint">
          <span className="pb-desktop-only">Or drop {photosOnly ? "photos" : "photos or a PDF"} here. </span>
          One photo per page, in order. Up to {MAX_PAGES} pages. Photos never carry your location.
        </p>
        <input ref={camera} type="file" accept="image/*" capture="environment" hidden tabIndex={-1} aria-hidden
          onChange={(e) => (void add([...(e.target.files ?? [])], "camera"), (e.target.value = ""))} />
        <input ref={pick} type="file" accept={accept} multiple hidden tabIndex={-1} aria-hidden
          onChange={(e) => (void add([...(e.target.files ?? [])], "upload"), (e.target.value = ""))} />
      </div>
      {problems.length ? (
        <ul className="pb-problems" role="alert">
          {problems.map((p, i) => <li key={i} className="field-error"><Icon name="status-danger" size={16} />{p}</li>)}
        </ul>
      ) : null}
      {pages.length ? (
        <ol className="pb-pages" aria-label="Pages of the bill">
          {pages.map((p, i) => {
            const isSent = sent?.has(p.id);
            return (
              <li key={p.id} className="pb-page">
                <PageThumb page={p} label={`Page ${i + 1}`} />
                <div className="pb-page-meta">
                  <span className="cell-main">Page {i + 1}</span>
                  <span className="cell-sub">{kindOf(p.prepared.mime) === "pdf" ? "PDF" : "Photo"} · {formatBytes(p.prepared.blob.size)}</span>
                  {isSent ? <Badge tone="success">Sent</Badge> : null}
                </div>
                {!isSent ? (
                  <div className="pb-page-actions">
                    <button type="button" className="icon-btn" aria-label={`Move page ${i + 1} earlier`} disabled={disabled || i === 0}
                      onClick={() => (onChange(movePage(pages, i, -1)), setSaid(`Page ${i + 1} is now page ${i}.`))}><Icon name="move-up" size={16} /></button>
                    <button type="button" className="icon-btn" aria-label={`Move page ${i + 1} later`} disabled={disabled || i === pages.length - 1}
                      onClick={() => (onChange(movePage(pages, i, 1)), setSaid(`Page ${i + 1} is now page ${i + 2}.`))}><Icon name="move-down" size={16} /></button>
                    <button type="button" className="icon-btn" aria-label={`Remove page ${i + 1}`} disabled={disabled}
                      onClick={() => (onChange(pages.filter((x) => x.id !== p.id)), setSaid(`Page ${i + 1} removed.`))}><Icon name="delete" size={16} /></button>
                  </div>
                ) : null}
              </li>
            );
          })}
        </ol>
      ) : null}
      <p className="sr-only" role="status" aria-live="polite">{said}</p>
    </div>
  );
}

/** A page's thumbnail from its bytes on this device; the URL is given back when it leaves. */
export function PageThumb({ page, label }: { page: Page; label: string }) {
  const [url, setUrl] = useState<string | null>(null);
  const isPdf = kindOf(page.prepared.mime) === "pdf";
  useEffect(() => {
    if (isPdf) return;
    const u = URL.createObjectURL(page.prepared.blob);
    setUrl(u);
    return () => URL.revokeObjectURL(u);
  }, [page.prepared.blob, isPdf]);
  return (
    <span className="pb-thumb">
      {isPdf ? <span className="att-icon"><Icon name="sales-invoice" size={32} /><span className="att-icon-label">PDF</span></span>
        : url ? <img src={url} alt={label} /> : <span className="spinner" aria-hidden />}
    </span>
  );
}

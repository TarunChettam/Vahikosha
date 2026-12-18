// The bill's pages beside the form: one page at a time, zoom in and out, step between pages.
// Photos come through the sign-in as object URLs, given back when the screen closes. A PDF opens
// in a new tab (a browser shows it better than a picture of it).

import { useEffect, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import { Banner, Button, Icon, Loading } from "../../../ui/kit";
import { apiPathOf, isImage, isPdf, PREPARING, isPreparing } from "../attachments/logic";
import { ObjectUrls } from "../attachments/urls";
import type { FileRow } from "./types";

const ZOOMS = [1, 1.5, 2, 3] as const;

function useUrls() {
  const ref = useRef<ObjectUrls | null>(null);
  useEffect(() => {
    const u = new ObjectUrls();
    ref.current = u;
    return () => {
      u.close();
      if (ref.current === u) ref.current = null;
    };
  }, []);
  return (f: FileRow) => {
    const u = ref.current ?? (ref.current = new ObjectUrls());
    return u.get(f.id, () => bridge.download(apiPathOf(f.url, f.workspace_id, f.id)));
  };
}

async function openPdf(f: FileRow) {
  const blob = await bridge.download(apiPathOf(f.url, f.workspace_id, f.id));
  const url = URL.createObjectURL(blob.type === "application/pdf" ? blob : new Blob([blob], { type: "application/pdf" }));
  const a = document.createElement("a");
  a.href = url;
  a.target = "_blank";
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

export function PageViewer({ files, compact }: { files: FileRow[]; compact?: boolean }) {
  const urlFor = useUrls();
  const [at, setAt] = useState(0);
  const [zoom, setZoom] = useState(0);
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  const [opening, setOpening] = useState(false);
  const i = Math.min(at, Math.max(0, files.length - 1));
  const f = files[i];
  useEffect(() => {
    setUrl(null);
    setError(null);
    if (!f || !isImage(f)) return;
    let live = true;
    urlFor(f).then((u) => live && setUrl(u), (e) => live && setError(isPreparing(e) ? PREPARING : "This page could not be loaded."));
    return () => {
      live = false;
    };
  }, [f?.id, tries]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!files.length) return <p className="muted pb-viewer-empty">No page yet.</p>;
  const z = ZOOMS[zoom]!;
  return (
    <section className={`pb-viewer${compact ? " pb-viewer-compact" : ""}`} aria-label="Bill pages">
      <div className="pb-viewer-bar">
        <span className="cell-main" aria-live="polite">Page {i + 1} of {files.length}</span>
        <span className="pb-viewer-tools">
          <button type="button" className="icon-btn" aria-label="Previous page" disabled={i === 0} onClick={() => setAt(i - 1)}><Icon name="back" size={16} /></button>
          <button type="button" className="icon-btn" aria-label="Next page" disabled={i >= files.length - 1} onClick={() => setAt(i + 1)}><Icon name="forward" size={16} /></button>
          {f && isImage(f) ? (
            <>
              <button type="button" className="icon-btn" aria-label="Zoom out" disabled={zoom === 0} onClick={() => setZoom(zoom - 1)}><Icon name="zoom-out" size={16} /></button>
              <span className="cell-sub pb-zoom" aria-label={`Zoom ${z * 100}%`}>{z * 100}%</span>
              <button type="button" className="icon-btn" aria-label="Zoom in" disabled={zoom === ZOOMS.length - 1} onClick={() => setZoom(zoom + 1)}><Icon name="zoom-in" size={16} /></button>
            </>
          ) : null}
        </span>
      </div>
      <div className="pb-stage" tabIndex={0} aria-label={`Page ${i + 1}, scroll to see all of it`}
        onKeyDown={(e) => {
          if (e.key === "+" || e.key === "=") (e.preventDefault(), setZoom((x) => Math.min(ZOOMS.length - 1, x + 1)));
          else if (e.key === "-") (e.preventDefault(), setZoom((x) => Math.max(0, x - 1)));
          else if (e.key === "PageDown") (e.preventDefault(), setAt(Math.min(files.length - 1, i + 1)));
          else if (e.key === "PageUp") (e.preventDefault(), setAt(Math.max(0, i - 1)));
        }}>
        {!f ? null : isPdf(f) ? (
          <div className="pb-pdf">
            <span className="att-icon"><Icon name="sales-invoice" size={48} /><span className="att-icon-label">PDF</span></span>
            <p className="cell-sub">{f.file_name}</p>
            <Button icon="export" busy={opening} onClick={() => (setOpening(true), void openPdf(f).catch(() => setError("The PDF could not be opened.")).finally(() => setOpening(false)))}>Open PDF</Button>
          </div>
        ) : error ? (
          <Banner tone={error === PREPARING ? "info" : "danger"} action={<Button size="sm" icon="refresh" onClick={() => setTries((n) => n + 1)}>Try again</Button>}>{error}</Banner>
        ) : url ? (
          <img src={url} alt={`Bill page ${i + 1}`} style={{ width: `${z * 100}%` }} />
        ) : <Loading label="Opening page" />}
      </div>
      {files.length > 1 ? (
        <ol className="pb-strip" aria-label="All pages">
          {files.map((x, n) => (
            <li key={x.id}>
              <button type="button" className="pb-strip-btn" aria-current={n === i ? "true" : undefined} onClick={() => setAt(n)} aria-label={`Show page ${n + 1}`}>
                {n + 1}{isPdf(x) ? " PDF" : ""}
              </button>
            </li>
          ))}
        </ol>
      ) : null}
    </section>
  );
}

// Loading, adding and removing the files of one thing, for the Attachments component. All
// calls go through the bridge with this browser tab's sign-in.

import { useCallback, useEffect, useRef, useState } from "react";
import { bridge } from "../../../bridge";
import type { Prepared } from "./image";
import { apiPathOf, explain, isDenied, listPath, removePath, uploadHeaders, uploadPath, type Attachment, type Listing, type RemovedResend, type TargetKind } from "./logic";
import { ObjectUrls } from "./urls";

/** Send one file. A resend of a file someone else removed meanwhile answers RemovedResend. */
export async function uploadFile(ws: string, kind: TargetKind, targetId: string, f: Prepared, clientId: string, caption: string | null): Promise<Attachment | RemovedResend> {
  return bridge.upload<Attachment | RemovedResend>(uploadPath(ws, kind, targetId, { clientId }), f.blob, f.mime, uploadHeaders(f.name, caption));
}

export function useAttachments(ws: string, kind: TargetKind, targetId: string, showRemoved: boolean) {
  const [data, setData] = useState<Listing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [denied, setDenied] = useState(false);
  const [loading, setLoading] = useState(false);
  const path = listPath(ws, kind, targetId, showRemoved);
  const live = useRef(path);
  live.current = path;

  /** Fetch the list again; returns it (null when it failed or the thing changed meanwhile). */
  const reload = useCallback(async (): Promise<Listing | null> => {
    setLoading(true);
    try {
      const out = await bridge.api<Listing>("GET", path);
      if (live.current !== path) return null;
      setData(out);
      setError(null);
      setDenied(false);
      return out;
    } catch (e) {
      if (live.current !== path) return null;
      setDenied(isDenied(e));
      setError(explain(e, "load"));
      return null;
    } finally {
      if (live.current === path) setLoading(false);
    }
  }, [path]);

  // A different thing: forget the old list so its files never show under the new one.
  useEffect(() => {
    setData((d) => (d && d.attachments.some((a) => a.target_id !== targetId || a.target_kind !== kind) ? null : d));
  }, [targetId, kind, ws]);
  useEffect(() => {
    void reload();
  }, [reload]);

  // Back online: fetch again, so the list is not left stale.
  useEffect(() => {
    const up = () => void reload();
    window.addEventListener("online", up);
    return () => window.removeEventListener("online", up);
  }, [reload]);

  /** Remove one file with a reason; returns the list as it is afterwards. */
  const remove = useCallback(async (id: string, reason: string): Promise<Listing | null> => {
    await bridge.api<Attachment>("POST", removePath(ws, id), { reason: reason.trim() });
    return reload();
  }, [ws, reload]);

  return { data, error, denied, loading, reload, remove };
}

/** Object URLs for this screen's files; every one is given back when the screen closes. */
export function useFileUrls(ws: string) {
  const ref = useRef<ObjectUrls | null>(null);
  const [, bump] = useState(0);
  useEffect(() => {
    const u = new ObjectUrls();
    ref.current = u;
    bump((n) => n + 1);
    return () => {
      u.close();
      if (ref.current === u) ref.current = null;
    };
  }, []);
  const urlFor = useCallback(
    (a: Attachment): Promise<string> => {
      const u = ref.current;
      if (!u) return Promise.reject(new Error("closed"));
      return u.get(a.id, () => bridge.download(apiPathOf(a.url, ws, a.id)));
    },
    [ws],
  );
  const peek = (id: string) => ref.current?.peek(id);
  const keepOnly = useCallback((ids: string[]) => ref.current?.keepOnly(ids), []);
  return { urlFor, peek, keepOnly, ready: !!ref.current };
}

/**
 * Open a PDF in a new tab from a blob URL (a plain link would not carry the sign-in). The URL is
 * given back after a minute, by when the new tab has read it.
 */
export async function openPdf(ws: string, a: Attachment): Promise<void> {
  const blob = await bridge.download(apiPathOf(a.url, ws, a.id));
  const url = URL.createObjectURL(blob.type === "application/pdf" ? blob : new Blob([blob], { type: "application/pdf" }));
  const link = document.createElement("a");
  link.href = url;
  link.target = "_blank";
  link.rel = "noopener";
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

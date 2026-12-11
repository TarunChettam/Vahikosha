// "Add photo" with no signal, on an offline order, return request or visit. The photo is shrunk
// and saved again as JPEG on the phone (no EXIF, so no location), kept encrypted, and sent after
// the thing it belongs to has reached Vahikosha (see photos.ts).

import { useEffect, useRef, useState } from "react";
import { Badge, Button } from "../ui/kit";
import { formatBytes, kindOf, newClientId, prepareFile, PrepareError } from "../shell/pages/attachments/image";
import type { OutboxItem } from "./outbox";
import { photoBody, photoBytes, photoItemFor, photosFor, PhotoTarget, PHOTOS_TOTAL_MAX_BYTES, PHOTO_MAX_BYTES } from "./photos";
import { getPhoto, savePhoto } from "./store";

const TOUCH = { minHeight: 44 } as const;

/** The button, the photos already waiting for this thing, and any problem in plain words. */
export function AddOfflinePhoto({ target, outbox, onSaved, compact }: { target: PhotoTarget; outbox: OutboxItem[]; onSaved: () => void; compact?: boolean }) {
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const mine = photosFor(outbox, target.id);
  const used = photoBytes(outbox);

  async function chosen(file: File | undefined) {
    if (!file) return;
    setError(null);
    setNote(null);
    if (kindOf(file.type, file.name) !== "image") return setError("Offline, only photos can be added. Add a PDF from Vahikosha when you are online.");
    setBusy(true);
    try {
      const p = await prepareFile(file, { image_bytes: PHOTO_MAX_BYTES, pdf_bytes: 0, mimes: ["image/jpeg"], max_files: 20 });
      const item = photoItemFor(outbox, target, { id: newClientId(), file_name: p.name, size: p.blob.size, width: p.width, height: p.height }, Date.now());
      await savePhoto(item, p.blob);
      setNote(`Photo saved on this phone (${formatBytes(p.blob.size)}). It is sent after the ${target.label.toLowerCase()}.`);
      onSaved();
    } catch (e) {
      setError(e instanceof PrepareError || e instanceof Error ? e.message : "The photo was not saved on this phone. Try again.");
    } finally {
      setBusy(false);
      if (input.current) input.current.value = "";
    }
  }

  return (
    <div className="stack-sm">
      <div className="filters">
        <input ref={input} className="sr-only" type="file" accept="image/*" capture="environment" tabIndex={-1} aria-hidden
          onChange={(e) => void chosen(e.target.files?.[0])} />
        <Button size={compact ? "sm" : "md"} icon="camera" style={TOUCH} busy={busy} onClick={() => input.current?.click()}>Add photo</Button>
        {mine.length ? <span className="cell-sub">{mine.length} photo{mine.length === 1 ? "" : "s"} saved on phone</span> : null}
      </div>
      {mine.length ? (
        <ul className="plain-list filters" aria-label={`Photos for this ${target.label.toLowerCase()}`}>
          {mine.map((x) => <PhotoThumb key={x.id} item={x} />)}
        </ul>
      ) : null}
      {note ? <p className="cell-sub" role="status">{note}</p> : null}
      {error ? <p className="field-error" role="alert">{error}</p> : null}
      {used > PHOTOS_TOTAL_MAX_BYTES * 0.8 ? <p className="cell-sub">Photo storage on this phone: {formatBytes(used)} of {formatBytes(PHOTOS_TOTAL_MAX_BYTES)} used.</p> : null}
      <p className="cell-sub">Photos never carry your location.</p>
    </div>
  );
}

function PhotoThumb({ item }: { item: OutboxItem }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let u: string | null = null;
    let live = true;
    void getPhoto(item.id).then((b) => {
      if (!b || !live) return;
      u = URL.createObjectURL(b);
      setUrl(u);
    });
    return () => {
      live = false;
      if (u) URL.revokeObjectURL(u);
    };
  }, [item.id]);
  const b = photoBody(item);
  return (
    <li className="cat-thumb" title={b.file_name}>
      {url ? <img src={url} alt={`Photo ${b.file_name}`} /> : <span className="cell-sub">Photo</span>}
      {item.error ? <Badge tone="danger">Not accepted</Badge> : null}
    </li>
  );
}

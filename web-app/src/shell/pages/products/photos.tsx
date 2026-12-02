import { useEffect, useState } from "react";
import { bridge } from "../../../bridge";
import { Icon } from "../../../ui/kit";
import { useSession } from "../../session";

// Product photos: shrunk in the browser before upload (at most 1600 px, plus a 400 px copy for
// lists and phones), and shown through signed-in downloads kept as object URLs for the visit.

const cache = new Map<string, Promise<string>>();

function photoUrl(path: string): Promise<string> {
  let p = cache.get(path);
  if (!p) {
    p = bridge.download(path).then((b) => URL.createObjectURL(b));
    p.catch(() => cache.delete(path));
    cache.set(path, p);
  }
  return p;
}

export function Photo({ id, thumb, alt, className }: { id: string | null; thumb?: boolean; alt: string; className?: string }) {
  const s = useSession();
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    setUrl(null);
    setFailed(false);
    if (!id) return;
    let live = true;
    photoUrl(s.ws(`/product-photos/${id}${thumb ? "?size=thumb" : ""}`))
      .then((u) => live && setUrl(u))
      .catch(() => live && setFailed(true));
    return () => {
      live = false;
    };
  }, [id, thumb, s]);
  if (!id || failed) {
    return <span className={`photo photo-none ${className ?? ""}`} aria-hidden={alt ? undefined : true}><Icon name="photo" size={32} /></span>;
  }
  if (!url) return <span className={`photo photo-loading ${className ?? ""}`} aria-hidden />;
  return <img className={`photo ${className ?? ""}`} src={url} alt={alt} loading="lazy" decoding="async" />;
}

function readImage(file: File): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      URL.revokeObjectURL(url);
      resolve(img);
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("That file is not a photo Vahikosha can read. Use a JPEG, PNG or WebP photo."));
    };
    img.src = url;
  });
}

function shrink(img: HTMLImageElement, max: number, quality: number): Promise<Blob> {
  const scale = Math.min(1, max / Math.max(img.naturalWidth, img.naturalHeight));
  const w = Math.max(1, Math.round(img.naturalWidth * scale));
  const h = Math.max(1, Math.round(img.naturalHeight * scale));
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) return Promise.reject(new Error("This browser cannot prepare photos."));
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, w, h);
  ctx.drawImage(img, 0, 0, w, h);
  return new Promise((resolve, reject) => canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("The photo could not be prepared."))), "image/jpeg", quality));
}

async function b64(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** A photo ready to send: a 1600 px JPEG and a 400 px JPEG, both base64. */
export async function makePhoto(file: File): Promise<{ mime: string; data: string; thumb: string }> {
  if (file.size > 40 * 1024 * 1024) throw new Error("That photo is too large (over 40 MB).");
  const img = await readImage(file);
  const [big, small] = await Promise.all([shrink(img, 1600, 0.85), shrink(img, 400, 0.8)]);
  if (big.size > 3 * 1024 * 1024) throw new Error("That photo is still over 3 MB after shrinking. Try another photo.");
  return { mime: "image/jpeg", data: await b64(big), thumb: await b64(small) };
}

// Getting a photo or PDF ready to send: pure helpers, no React and no network, so the offline
// desk can use the same rules for photos taken without signal.
//
// Photos never carry GPS (Tarun's rule from 5c). Drawing the photo on a canvas and saving it again
// as JPEG keeps only the pixels, so EXIF (GPS, camera, time) is left behind. The server takes
// metadata out again before storing, so a file that skips this step is still cleaned there.

export const MAX_SIDE = 1600;
export const JPEG_QUALITY = 0.82;

/** The server's limits, as GET /attachments returns them. */
export type Limits = { image_bytes: number; pdf_bytes: number; mimes: string[]; max_files: number };

/** Used until the listing has loaded (the same numbers as the server). */
export const DEFAULT_LIMITS: Limits = {
  image_bytes: 5 * 1024 * 1024,
  pdf_bytes: 10 * 1024 * 1024,
  mimes: ["image/jpeg", "image/png", "image/webp", "application/pdf"],
  max_files: 20,
};

/** A photo straight from a phone camera can be large; beyond this we do not try to open it. */
export const MAX_SOURCE_IMAGE_BYTES = 40 * 1024 * 1024;

export type Kind = "image" | "pdf" | "other";

export function kindOf(type: string, name = ""): Kind {
  const t = type.toLowerCase();
  if (t === "application/pdf" || (!t && /\.pdf$/i.test(name))) return "pdf";
  if (t.startsWith("image/") || (!t && /\.(jpe?g|png|webp|heic|heif)$/i.test(name))) return "image";
  return "other";
}

/** "2.4 MB", "830 KB". */
export function formatBytes(n: number): string {
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(n >= 10 * 1024 * 1024 ? 0 : 1).replace(/\.0$/, "")} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} bytes`;
}

/** The size to draw at: at most `max` on the long side, never larger than the original. */
export function fitWithin(width: number, height: number, max = MAX_SIDE): { width: number; height: number } {
  if (!(width > 0) || !(height > 0)) return { width: 0, height: 0 };
  const scale = Math.min(1, max / Math.max(width, height));
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

/**
 * Can this file be attached at all? Checked before any work, in plain words. `activeCount` is how
 * many files the thing already has. Images are checked again after shrinking (see checkPrepared).
 */
export function checkChosen(file: { type: string; size: number; name: string }, limits: Limits, activeCount: number): string | null {
  if (activeCount >= limits.max_files) return `This already has ${limits.max_files} files. Remove one before adding another.`;
  if (file.size <= 0) return "This file is empty. Choose another file.";
  const k = kindOf(file.type, file.name);
  if (k === "other") return "Attach a photo (JPEG, PNG or WebP) or a PDF.";
  if (k === "pdf" && file.size > limits.pdf_bytes) return `This PDF is larger than ${formatBytes(limits.pdf_bytes)}. A PDF must be ${formatBytes(limits.pdf_bytes)} or smaller.`;
  if (k === "image" && file.size > MAX_SOURCE_IMAGE_BYTES) return `This photo is ${formatBytes(file.size)}, too large to open. Choose a smaller photo.`;
  return null;
}

/** After shrinking: the bytes that will actually be sent. */
export function checkPrepared(p: { mime: string; size: number }, limits: Limits): string | null {
  if (!limits.mimes.includes(p.mime)) return "Attach a photo (JPEG, PNG or WebP) or a PDF.";
  if (p.mime === "application/pdf") return p.size > limits.pdf_bytes ? `A PDF must be ${formatBytes(limits.pdf_bytes)} or smaller.` : null;
  return p.size > limits.image_bytes ? `Even after shrinking, this photo is larger than ${formatBytes(limits.image_bytes)}. A photo must be ${formatBytes(limits.image_bytes)} or smaller.` : null;
}

/** "IMG_2041.HEIC" -> "IMG_2041.jpg"; empty -> "photo.jpg". */
export function jpegName(name: string): string {
  const base = name.replace(/\.[A-Za-z0-9]{1,5}$/, "").trim();
  return `${base || "photo"}.jpg`;
}

/**
 * An ID made on this device for the file, so sending it again (a retry after a dropped
 * connection) stores one file. The server takes 8 to 64 letters, digits, '-' and '_'.
 */
export function newClientId(): string {
  const c = (globalThis as { crypto?: Crypto }).crypto;
  if (c?.randomUUID) return c.randomUUID();
  const b = new Uint8Array(16);
  if (c?.getRandomValues) c.getRandomValues(b);
  else for (let i = 0; i < b.length; i++) b[i] = Math.floor(Math.random() * 256);
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

export function isValidClientId(id: string): boolean {
  return /^[A-Za-z0-9_-]{8,64}$/.test(id);
}

/** What is sent: the bytes, their type, the file name, and the photo's size if it is one. */
export type Prepared = { blob: Blob; mime: string; name: string; width: number | null; height: number | null };

/** The browser parts, passed in so the logic can be tested without a browser. */
export type Painter = {
  decode(file: Blob): Promise<{ width: number; height: number; source: unknown; close?: () => void }>;
  encode(source: unknown, width: number, height: number, quality: number): Promise<Blob>;
};

/** The real browser painter: createImageBitmap (turned upright from EXIF) and a canvas. */
export function browserPainter(): Painter | null {
  if (typeof createImageBitmap === "undefined" || typeof document === "undefined") return null;
  return {
    async decode(file) {
      const bmp = await createImageBitmap(file, { imageOrientation: "from-image" });
      return { width: bmp.width, height: bmp.height, source: bmp, close: () => bmp.close() };
    },
    encode(source, width, height, quality) {
      const c = document.createElement("canvas");
      c.width = width;
      c.height = height;
      const g = c.getContext("2d");
      if (!g) return Promise.reject(new Error("no canvas"));
      // JPEG has no transparency: put PNG/WebP see-through parts on white, not black.
      g.fillStyle = "#fff";
      g.fillRect(0, 0, width, height);
      g.drawImage(source as CanvasImageSource, 0, 0, width, height);
      return new Promise((ok, fail) => c.toBlob((b) => (b ? ok(b) : fail(new Error("encode"))), "image/jpeg", quality));
    },
  };
}

export class PrepareError extends Error {}

/** Supplier bill pages (Purchases): small print needs more pixels than a shelf photo. */
export const BILL_PAGE_MAX_SIDE = 2400;

/**
 * Get a chosen file ready: a photo is shrunk to at most `maxSide` px (1600 unless asked) and saved
 * again as JPEG 0.82 (which leaves EXIF and GPS behind); a PDF goes as it is. Throws PrepareError
 * with a plain message.
 */
export async function prepareFile(
  file: File | (Blob & { name: string }),
  limits: Limits = DEFAULT_LIMITS,
  painter: Painter | null = browserPainter(),
  maxSide = MAX_SIDE,
): Promise<Prepared> {
  const k = kindOf(file.type, file.name);
  const pre = checkChosen(file, limits, 0);
  if (pre) throw new PrepareError(pre);
  let out: Prepared;
  if (k === "pdf") {
    out = { blob: file, mime: "application/pdf", name: file.name || "document.pdf", width: null, height: null };
  } else {
    if (!painter) throw new PrepareError("This browser cannot get photos ready to send. Use a recent Chrome, Edge or Safari.");
    let img: Awaited<ReturnType<Painter["decode"]>>;
    try {
      img = await painter.decode(file);
    } catch {
      throw new PrepareError("This photo could not be opened. Take it again, or choose a JPEG or PNG.");
    }
    try {
      const size = fitWithin(img.width, img.height, maxSide);
      if (!size.width) throw new PrepareError("This photo could not be opened. Take it again, or choose a JPEG or PNG.");
      let blob: Blob;
      try {
        blob = await painter.encode(img.source, size.width, size.height, JPEG_QUALITY);
      } catch {
        throw new PrepareError("This photo could not be made ready to send. Try again.");
      }
      out = { blob, mime: "image/jpeg", name: jpegName(file.name), width: size.width, height: size.height };
    } finally {
      img.close?.();
    }
  }
  const post = checkPrepared({ mime: out.mime, size: out.blob.size }, limits);
  if (post) throw new PrepareError(post);
  return out;
}

/** Back-compat name for the offline desk: a photo only. */
export const prepareImage = (file: File, limits?: Limits, painter?: Painter | null) => prepareFile(file, limits, painter);

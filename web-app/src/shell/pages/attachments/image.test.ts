import { describe, expect, it } from "vitest";
import {
  BILL_PAGE_MAX_SIDE, DEFAULT_LIMITS, JPEG_QUALITY, MAX_SIDE, PrepareError, checkChosen, checkPrepared, fitWithin, formatBytes, isValidClientId, jpegName, kindOf,
  newClientId, prepareFile, type Painter,
} from "./image";

const MB = 1024 * 1024;
const file = (name: string, type: string, size: number) => Object.assign(new Blob([new Uint8Array(size)], { type }), { name });

/** A painter that records what it was asked to draw and returns `out` bytes as the JPEG. */
function fakePainter(w: number, h: number, out = 1000) {
  const calls: { width: number; height: number; quality: number }[] = [];
  let closed = 0;
  const p: Painter = {
    decode: async () => ({ width: w, height: h, source: "bitmap", close: () => void closed++ }),
    encode: async (_src, width, height, quality) => {
      calls.push({ width, height, quality });
      return new Blob([new Uint8Array(out)], { type: "image/jpeg" });
    },
  };
  return { p, calls, closed: () => closed };
}

describe("fitWithin", () => {
  it("keeps the long side at most 1600 px, keeping the shape", () => {
    expect(MAX_SIDE).toBe(1600);
    expect(fitWithin(4000, 3000)).toEqual({ width: 1600, height: 1200 });
    expect(fitWithin(3000, 4000)).toEqual({ width: 1200, height: 1600 });
    expect(fitWithin(1600, 900)).toEqual({ width: 1600, height: 900 });
  });
  it("never makes a small photo larger", () => {
    expect(fitWithin(800, 600)).toEqual({ width: 800, height: 600 });
  });
  it("never goes below 1 px and treats nonsense sizes as nothing", () => {
    expect(fitWithin(10000, 1)).toEqual({ width: 1600, height: 1 });
    expect(fitWithin(0, 100)).toEqual({ width: 0, height: 0 });
    expect(fitWithin(NaN, 100)).toEqual({ width: 0, height: 0 });
  });
});

describe("checkChosen", () => {
  it("accepts photos and PDFs within the limits", () => {
    expect(checkChosen(file("a.jpg", "image/jpeg", 2 * MB), DEFAULT_LIMITS, 0)).toBeNull();
    expect(checkChosen(file("b.pdf", "application/pdf", 10 * MB), DEFAULT_LIMITS, 0)).toBeNull();
    // A large camera photo is fine before shrinking; it is checked again after.
    expect(checkChosen(file("c.heic", "image/heic", 12 * MB), DEFAULT_LIMITS, 0)).toBeNull();
  });
  it("refuses other kinds, empty files and a too large PDF, in plain words", () => {
    expect(checkChosen(file("x.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", 100), DEFAULT_LIMITS, 0)).toMatch(/photo .* or a PDF/);
    expect(checkChosen(file("e.jpg", "image/jpeg", 0), DEFAULT_LIMITS, 0)).toMatch(/empty/);
    expect(checkChosen(file("big.pdf", "application/pdf", 10 * MB + 1), DEFAULT_LIMITS, 0)).toBe("This PDF is larger than 10 MB. A PDF must be 10 MB or smaller.");
    expect(checkChosen(file("huge.jpg", "image/jpeg", 41 * MB), DEFAULT_LIMITS, 0)).toMatch(/too large to open/);
  });
  it("refuses a 21st file", () => {
    expect(checkChosen(file("a.jpg", "image/jpeg", 100), DEFAULT_LIMITS, 20)).toBe("This already has 20 files. Remove one before adding another.");
    expect(checkChosen(file("a.jpg", "image/jpeg", 100), DEFAULT_LIMITS, 19)).toBeNull();
  });
  it("works out the kind from the name when the browser gives no type", () => {
    expect(kindOf("", "scan.PDF")).toBe("pdf");
    expect(kindOf("", "IMG_1.jpeg")).toBe("image");
    expect(kindOf("", "notes.txt")).toBe("other");
  });
});

describe("checkPrepared", () => {
  it("holds a shrunk photo to 5 MB and a PDF to 10 MB", () => {
    expect(checkPrepared({ mime: "image/jpeg", size: 5 * MB }, DEFAULT_LIMITS)).toBeNull();
    expect(checkPrepared({ mime: "image/jpeg", size: 5 * MB + 1 }, DEFAULT_LIMITS)).toMatch(/must be 5 MB or smaller/);
    expect(checkPrepared({ mime: "application/pdf", size: 10 * MB + 1 }, DEFAULT_LIMITS)).toMatch(/10 MB or smaller/);
    expect(checkPrepared({ mime: "image/gif", size: 10 }, DEFAULT_LIMITS)).toMatch(/JPEG, PNG or WebP/);
  });
  it("follows the server's limits when they differ", () => {
    expect(checkPrepared({ mime: "image/jpeg", size: 2 * MB }, { ...DEFAULT_LIMITS, image_bytes: MB })).toMatch(/1 MB or smaller/);
  });
});

describe("prepareFile", () => {
  it("shrinks a photo to 1600 px and saves it again as JPEG 0.82 (which drops EXIF)", async () => {
    const f = fakePainter(4032, 3024);
    const out = await prepareFile(file("IMG_2041.HEIC", "image/heic", 3 * MB), DEFAULT_LIMITS, f.p);
    expect(f.calls).toEqual([{ width: 1600, height: 1200, quality: JPEG_QUALITY }]);
    expect(JPEG_QUALITY).toBe(0.82);
    expect(out.mime).toBe("image/jpeg");
    expect(out.name).toBe("IMG_2041.jpg");
    expect([out.width, out.height]).toEqual([1600, 1200]);
    expect(f.closed()).toBe(1);
  });
  it("keeps more pixels for a supplier bill page when asked", async () => {
    const f = fakePainter(4032, 3024);
    const out = await prepareFile(file("bill.jpg", "image/jpeg", 3 * MB), DEFAULT_LIMITS, f.p, BILL_PAGE_MAX_SIDE);
    expect(f.calls).toEqual([{ width: 2400, height: 1800, quality: JPEG_QUALITY }]);
    expect([out.width, out.height]).toEqual([2400, 1800]);
  });
  it("re-encodes even a small JPEG, so its metadata never goes as it was", async () => {
    const f = fakePainter(640, 480);
    const src = file("small.jpg", "image/jpeg", 50_000);
    const out = await prepareFile(src, DEFAULT_LIMITS, f.p);
    expect(f.calls).toHaveLength(1);
    expect(out.blob).not.toBe(src);
  });
  it("sends a PDF as it is, without drawing", async () => {
    const f = fakePainter(1, 1);
    const src = file("bill.pdf", "application/pdf", 2 * MB);
    const out = await prepareFile(src, DEFAULT_LIMITS, f.p);
    expect(out.blob).toBe(src);
    expect(out.mime).toBe("application/pdf");
    expect(f.calls).toHaveLength(0);
  });
  it("refuses a photo still over the limit after shrinking", async () => {
    const f = fakePainter(4000, 3000, 6 * MB);
    await expect(prepareFile(file("noisy.png", "image/png", 8 * MB), DEFAULT_LIMITS, f.p)).rejects.toThrow(/Even after shrinking/);
  });
  it("says so plainly when a photo cannot be opened or the browser cannot draw", async () => {
    const broken: Painter = { decode: async () => Promise.reject(new Error("bad")), encode: async () => new Blob() };
    await expect(prepareFile(file("x.jpg", "image/jpeg", 100), DEFAULT_LIMITS, broken)).rejects.toBeInstanceOf(PrepareError);
    await expect(prepareFile(file("x.jpg", "image/jpeg", 100), DEFAULT_LIMITS, null)).rejects.toThrow(/cannot get photos ready/);
  });
  it("closes the decoded photo even when saving it fails", async () => {
    let closed = false;
    const p: Painter = {
      decode: async () => ({ width: 10, height: 10, source: 1, close: () => void (closed = true) }),
      encode: async () => Promise.reject(new Error("no")),
    };
    await expect(prepareFile(file("x.jpg", "image/jpeg", 100), DEFAULT_LIMITS, p)).rejects.toThrow(/could not be made ready/);
    expect(closed).toBe(true);
  });
  it("refuses an unsupported file before any work", async () => {
    const f = fakePainter(1, 1);
    await expect(prepareFile(file("a.zip", "application/zip", 100), DEFAULT_LIMITS, f.p)).rejects.toThrow(/photo .* or a PDF/);
  });
});

describe("names and IDs", () => {
  it("names the JPEG after the original", () => {
    expect(jpegName("IMG_1.PNG")).toBe("IMG_1.jpg");
    expect(jpegName("shop front.webp")).toBe("shop front.jpg");
    expect(jpegName("")).toBe("photo.jpg");
  });
  it("makes IDs the server accepts, different each time", () => {
    const a = newClientId();
    const b = newClientId();
    expect(isValidClientId(a)).toBe(true);
    expect(a).not.toBe(b);
    expect(isValidClientId("short")).toBe(false);
    expect(isValidClientId("has space in it")).toBe(false);
  });
  it("writes sizes the way people read them", () => {
    expect(formatBytes(830 * 1024)).toBe("830 KB");
    expect(formatBytes(2.4 * MB)).toBe("2.4 MB");
    expect(formatBytes(12 * MB)).toBe("12 MB");
    expect(formatBytes(500)).toBe("500 bytes");
  });
});

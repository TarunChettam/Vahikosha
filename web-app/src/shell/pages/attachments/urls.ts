// Object URLs for files fetched with the sign-in (an <img> cannot send the token itself). Each
// screen keeps its own set and gives every URL back when the files leave the screen or the
// screen closes, so a long session does not keep photos in memory.

export type UrlMaker = { create(b: Blob): string; revoke(u: string): void };

const browserUrls: UrlMaker = {
  create: (b) => URL.createObjectURL(b),
  revoke: (u) => URL.revokeObjectURL(u),
};

export class ObjectUrls {
  private urls = new Map<string, string>();
  private loading = new Map<string, Promise<string>>();
  private closed = false;

  constructor(private maker: UrlMaker = browserUrls) {}

  /** The URL for this key, if it is already made. */
  peek(key: string): string | undefined {
    return this.urls.get(key);
  }

  /** The URL for this key, fetching the bytes once. */
  get(key: string, load: () => Promise<Blob>): Promise<string> {
    const have = this.urls.get(key);
    if (have) return Promise.resolve(have);
    let p = this.loading.get(key);
    if (!p) {
      p = load().then((b) => {
        this.loading.delete(key);
        // Closed (or dropped) while fetching: never hand out a URL nobody will give back.
        if (this.closed) throw new Error("closed");
        const u = this.maker.create(b);
        this.urls.set(key, u);
        return u;
      });
      p.catch(() => this.loading.delete(key));
      this.loading.set(key, p);
    }
    return p;
  }

  /** Give back the URLs of keys no longer on screen. */
  keepOnly(keys: Iterable<string>): void {
    const keep = new Set(keys);
    for (const [k, u] of this.urls) {
      if (!keep.has(k)) {
        this.maker.revoke(u);
        this.urls.delete(k);
      }
    }
  }

  /** Give back every URL (the screen closed). */
  close(): void {
    this.closed = true;
    for (const u of this.urls.values()) this.maker.revoke(u);
    this.urls.clear();
  }

  get size(): number {
    return this.urls.size;
  }
}

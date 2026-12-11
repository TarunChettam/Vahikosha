import { afterEach, describe, expect, it, vi } from "vitest";
import { GEO_OPTIONS, statusForError, takeLocationOnce } from "./geo";

type GeoLike = Pick<Geolocation, "getCurrentPosition">;

/** A browser's geolocation that answers as told, and records how it was asked. */
function fakeGeo(answer: (ok: PositionCallback, fail: PositionErrorCallback) => void) {
  const asked: (PositionOptions | undefined)[] = [];
  const watchPosition = vi.fn();
  const geo = {
    getCurrentPosition: (ok: PositionCallback, fail?: PositionErrorCallback | null, opts?: PositionOptions) => {
      asked.push(opts);
      answer(ok, fail ?? (() => undefined));
    },
    watchPosition,
  };
  return { geo: geo as unknown as GeoLike, asked, watchPosition };
}
const pos = (lat: number, lng: number, accuracy: number) => ({ coords: { latitude: lat, longitude: lng, accuracy }, timestamp: 0 }) as unknown as GeolocationPosition;
const err = (code: number) => ({ code, message: "" }) as GeolocationPositionError;

afterEach(() => vi.useRealTimers());

// offline/geo.ts reuses the online screens' reader (shell/pages/visits/geo.ts); these check the
// contract the offline check-in relies on.
describe("the location is taken once, at check-in", () => {
  it("asks once, with high accuracy, 15 seconds and no cached reading; never watches", async () => {
    const f = fakeGeo((ok) => ok(pos(12.3052, 76.6552, 14.6)));
    const r = await takeLocationOnce(f.geo);
    expect(r).toEqual({ location: { lat: 12.3052, lng: 76.6552, accuracy_m: 14.6 }, location_status: "ok" });
    expect(f.asked).toEqual([{ enableHighAccuracy: true, timeout: 15_000, maximumAge: 0 }]);
    expect(GEO_OPTIONS).toEqual({ enableHighAccuracy: true, timeout: 15_000, maximumAge: 0 });
    expect(f.watchPosition).not.toHaveBeenCalled();
  });

  it("turns a refusal, no fix or a timeout into the reason, with no coordinates", async () => {
    for (const [code, status] of [[1, "denied"], [2, "unavailable"], [3, "timeout"]] as const) {
      const r = await takeLocationOnce(fakeGeo((_ok, fail) => fail(err(code))).geo);
      expect(r).toEqual({ location: null, location_status: status });
    }
    expect(statusForError(undefined)).toBe("unavailable");
  });

  it("with no geolocation in the browser, or one that throws, the check-in goes on without it", async () => {
    expect(await takeLocationOnce(null)).toEqual({ location: null, location_status: "unavailable" });
    const throwing = { getCurrentPosition: () => { throw new Error("insecure"); } } as unknown as GeoLike;
    expect(await takeLocationOnce(throwing)).toEqual({ location: null, location_status: "unavailable" });
  });

  it("a browser that never answers (prompt left open) gives a timeout; the check-in still saves", async () => {
    vi.useFakeTimers();
    const p = takeLocationOnce(fakeGeo(() => undefined).geo, 17_000);
    let done = false;
    void p.then(() => (done = true));
    await vi.advanceTimersByTimeAsync(16_000);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(1_100);
    expect(await p).toEqual({ location: null, location_status: "timeout" });
  });

  it("a reading outside the earth's ranges is not used", async () => {
    expect(await takeLocationOnce(fakeGeo((ok) => ok(pos(120, 76, 5))).geo)).toEqual({ location: null, location_status: "unavailable" });
    expect(await takeLocationOnce(fakeGeo((ok) => ok(pos(12, 76, Number.NaN))).geo)).toEqual({ location: null, location_status: "unavailable" });
  });

  it("answers once even if the browser calls back twice", async () => {
    const r = await takeLocationOnce(fakeGeo((ok, fail) => (ok(pos(1, 2, 3)), fail(err(1)))).geo);
    expect(r.location_status).toBe("ok");
  });
});

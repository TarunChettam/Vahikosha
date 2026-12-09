// The one place that asks the browser for a location: once, at check-in, for that visit only.
// It uses getCurrentPosition (one reading) and never watchPosition: nothing here follows the
// person around, runs in the background or asks again later. A refusal, a timeout or a phone
// without location still lets the check-in save, with that status.

import { geoErrorStatus, geoFromReading, type GeoResult } from "./logic";

/** High accuracy, at most 15 seconds, and never a reading kept from earlier. */
export const GEO_OPTIONS: PositionOptions = { enableHighAccuracy: true, timeout: 15_000, maximumAge: 0 };

/** If the browser never answers (a permission prompt left open), give up after this long. */
export const HARD_LIMIT_MS = 60_000;

type GeoLike = Pick<Geolocation, "getCurrentPosition">;

function browserGeo(): GeoLike | null {
  return typeof navigator !== "undefined" && navigator.geolocation ? navigator.geolocation : null;
}

/**
 * Take the location once. Never rejects: a failure comes back as location_status
 * ('denied' | 'unavailable' | 'timeout') with no location.
 */
export function takeLocationOnce(geo: GeoLike | null = browserGeo(), limitMs = HARD_LIMIT_MS): Promise<GeoResult> {
  return new Promise((resolve) => {
    if (!geo || typeof geo.getCurrentPosition !== "function") return resolve({ location: null, location_status: "unavailable" });
    let done = false;
    const finish = (r: GeoResult) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      resolve(r);
    };
    const timer = setTimeout(() => finish({ location: null, location_status: "timeout" }), limitMs);
    try {
      geo.getCurrentPosition(
        (pos) => finish(geoFromReading(pos.coords)),
        (err) => finish({ location: null, location_status: geoErrorStatus(err?.code) }),
        GEO_OPTIONS,
      );
    } catch {
      finish({ location: null, location_status: "unavailable" });
    }
  });
}

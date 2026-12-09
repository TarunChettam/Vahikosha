// The phone's location for an offline visit check-in. It reuses the online screens' one reader
// (shell/pages/visits/geo.ts): one getCurrentPosition reading at check-in, high accuracy, 15 s,
// maximumAge 0, never watchPosition. A refusal or a timeout does not stop the check-in; it is
// saved with the reason (location_status) and no coordinates.

import type { LocationStatus } from "../shell/pages/visits/types";
export type { LocationStatus } from "../shell/pages/visits/types";
export type { Location as VisitLocation } from "../shell/pages/visits/types";
export type { GeoResult as Reading } from "../shell/pages/visits/logic";
export { GEO_OPTIONS, takeLocationOnce } from "../shell/pages/visits/geo";
export { geoErrorStatus as statusForError } from "../shell/pages/visits/logic";

/** Words for the offline screen. */
export const LOCATION_WORD: Record<LocationStatus, string> = {
  ok: "Location taken",
  denied: "Location not allowed",
  unavailable: "Location not found",
  timeout: "Location took too long",
};

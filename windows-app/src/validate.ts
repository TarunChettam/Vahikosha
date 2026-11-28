// Client-side checks that mirror the server's rules, so people see problems as they type.
// The server still checks everything; these only make the forms friendlier.

export const MIN_PASSWORD = 10;

export function loginIdError(v: string): string | null {
  const id = v.trim().toLowerCase();
  if (!id) return "Enter a user ID.";
  if (id.length < 3 || id.length > 64) return "Use 3 to 64 characters.";
  if (!/^[a-z0-9._@-]+$/.test(id)) return "Use letters, digits, dot, dash, underscore or @ only.";
  return null;
}

export function passwordError(v: string): string | null {
  if ([...v].length < MIN_PASSWORD) return `Use at least ${MIN_PASSWORD} characters. A short sentence is easy to remember.`;
  return null;
}

export function isPan(p: string): boolean {
  return /^[A-Z]{5}[0-9]{4}[A-Z]$/.test(p);
}

const GST_CHARS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

export function isGstin(g: string): boolean {
  if (!/^[0-9]{2}[A-Z0-9]{13}$/.test(g) || !isPan(g.slice(2, 12))) return false;
  let sum = 0;
  for (let i = 0; i < 14; i++) {
    const v = GST_CHARS.indexOf(g[i]!);
    if (v < 0) return false;
    const p = v * (i % 2 === 0 ? 1 : 2);
    sum += Math.floor(p / 36) + (p % 36);
  }
  return g[14] === GST_CHARS[(36 - (sum % 36)) % 36];
}

export function gstinError(v: string): string | null {
  const g = v.trim().toUpperCase();
  if (!g) return null;
  if (g.length !== 15) return "A GSTIN has 15 characters.";
  return isGstin(g) ? null : "This GSTIN is not valid. Check it against your GST certificate.";
}

export function panError(v: string): string | null {
  const p = v.trim().toUpperCase();
  if (!p) return null;
  return isPan(p) ? null : "A PAN looks like ABCDE1234F.";
}

/** State code from a valid GSTIN (its first two digits). */
export function stateFromGstin(v: string): string | null {
  const g = v.trim().toUpperCase();
  return isGstin(g) ? g.slice(0, 2) : null;
}

export const STATES: [string, string][] = [
  ["01", "Jammu and Kashmir"], ["02", "Himachal Pradesh"], ["03", "Punjab"], ["04", "Chandigarh"],
  ["05", "Uttarakhand"], ["06", "Haryana"], ["07", "Delhi"], ["08", "Rajasthan"], ["09", "Uttar Pradesh"],
  ["10", "Bihar"], ["11", "Sikkim"], ["12", "Arunachal Pradesh"], ["13", "Nagaland"], ["14", "Manipur"],
  ["15", "Mizoram"], ["16", "Tripura"], ["17", "Meghalaya"], ["18", "Assam"], ["19", "West Bengal"],
  ["20", "Jharkhand"], ["21", "Odisha"], ["22", "Chhattisgarh"], ["23", "Madhya Pradesh"], ["24", "Gujarat"],
  ["26", "Dadra and Nagar Haveli and Daman and Diu"], ["27", "Maharashtra"], ["29", "Karnataka"], ["30", "Goa"],
  ["31", "Lakshadweep"], ["32", "Kerala"], ["33", "Tamil Nadu"], ["34", "Puducherry"],
  ["35", "Andaman and Nicobar Islands"], ["36", "Telangana"], ["37", "Andhra Pradesh"], ["38", "Ladakh"],
  ["97", "Other Territory"],
];

export const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/** Accepts the pairing QR text (JSON) and returns its parts, or null if it is not one. */
export function parsePairingQr(text: string): { code: string; cert_sha256: string; hosts: string[]; port: number } | null {
  try {
    const v = JSON.parse(text.trim());
    if (v && v.v === 1 && typeof v.code === "string" && typeof v.cert_sha256 === "string") {
      return { code: v.code, cert_sha256: v.cert_sha256, hosts: Array.isArray(v.hosts) ? v.hosts : [], port: Number(v.port) || 8471 };
    }
  } catch {
    /* not JSON */
  }
  return null;
}

export function normaliseFingerprint(v: string): string | null {
  const s = v.replace(/[^0-9a-f]/gi, "").toLowerCase();
  return s.length === 64 ? s : null;
}

// Money and quantities as Vahikosha stores them: paise and thousandths, Tally's signs
// (negative = debit). Indian grouping (1,23,456.00) everywhere.

const inr = new Intl.NumberFormat("en-IN", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

/** 123456789 paise -> "12,34,567.89". Exact: no floating point on the paise. */
export function rupees(paise: number): string {
  const neg = paise < 0;
  const p = Math.abs(Math.trunc(paise));
  const whole = Math.floor(p / 100);
  const frac = String(p % 100).padStart(2, "0");
  const grouped = inr.format(whole).replace(/\.00$/, "");
  return `${neg ? "-" : ""}${grouped}.${frac}`;
}

/** A balance with Dr/Cr instead of a sign, as accountants read it. */
export function drCr(paise: number): string {
  if (paise === 0) return "0.00";
  return `${rupees(Math.abs(paise))} ${paise < 0 ? "Dr" : "Cr"}`;
}

/** 10500 thousandths -> "10.5". */
export function qty(thousandths: number, unit?: string | null): string {
  const n = thousandths / 1000;
  const s = Number.isInteger(n) ? inr.format(n).replace(/\.00$/, "") : String(n);
  return unit ? `${s} ${unit}` : s;
}

/** 1800 basis points -> "18%". */
export function percent(bp: number | null | undefined): string {
  if (bp == null) return "—";
  return `${bp / 100}%`;
}

/** "2024-11-05" -> "05-11-2024", the brief's date format. */
export function dmy(iso: string | null | undefined): string {
  if (!iso || iso.length < 10) return "—";
  return `${iso.slice(8, 10)}-${iso.slice(5, 7)}-${iso.slice(0, 4)}`;
}

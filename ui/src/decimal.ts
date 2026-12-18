/**
 * Exact decimal parsing, comparison, addition, scaling, tie-checking, and formatting
 * implemented purely on strings and BigInt (ui_components_spec §5, §9).
 *
 * Invariant: NO amount is ever parsed to JavaScript `Number` for display, sorting, totals,
 * variance, scaling, or tie checking.
 */

export interface ExactDecimal {
  /** Signed scaled integer coefficient. */
  coef: bigint;
  /** Number of digits after the decimal point (>= 0). */
  scale: number;
}

export interface ParsedAmount {
  /** Null when blank (blank is never zero). */
  dec: ExactDecimal | null;
  /** Trailing currency or unit text, e.g. "USD", "seat", "USD/seat", "%". */
  unit: string;
  /** Original canonical string. */
  raw: string;
  /** True when the input represents a blank/missing cell. */
  blank: boolean;
}

export type ScaleMode = "units" | "thousands" | "millions" | "billions";
export type SignStyle = "minus" | "parens";

export interface FormatOptions {
  scale?: ScaleMode;
  signStyle?: SignStyle;
  /** Decimal places to display after scaling (if omitted, keeps exact or 2 for scaled). */
  decimals?: number;
  /** Include the currency/unit suffix in the formatted string. Default true. */
  includeUnit?: boolean;
}

const TEN = 10n;

function pow10(n: number): bigint {
  return TEN ** BigInt(n);
}

/**
 * Parse a canonical decimal string such as "-1234.50", "0", "42.125" into `{coef, scale}`.
 * Accepts optional leading +/-; rejects NaN, Infinity, scientific notation, or junk.
 */
export function parseDecimal(text: string): ExactDecimal | null {
  const s = text.trim();
  if (!s) return null;
  const m = /^([+-])?(\d+)(?:\.(\d+))?$/.exec(s);
  if (!m) return null;
  const neg = m[1] === "-";
  const intPart = m[2];
  const fracPart = m[3] ?? "";
  const digits = intPart + fracPart;
  let coef = BigInt(digits);
  if (neg && coef !== 0n) coef = -coef;
  return { coef, scale: fracPart.length };
}

/**
 * Parse a cell value returned by ftern: `null` / `""` -> blank (NOT zero!),
 * `"1200.50 USD"` -> `{dec, unit: "USD"}`, `"-42.5%"` -> `{dec, unit: "%"}`.
 */
export function parseAmount(value: unknown): ParsedAmount {
  if (value === null || value === undefined) {
    return { dec: null, unit: "", raw: "", blank: true };
  }
  const raw = String(value).trim();
  if (raw === "") {
    return { dec: null, unit: "", raw: "", blank: true };
  }
  // Match optional percent or space-separated unit/currency.
  const pct = /^([+-]?\d+(?:\.\d+)?)%$/.exec(raw);
  if (pct) {
    const dec = parseDecimal(pct[1]);
    return { dec, unit: "%", raw, blank: false };
  }
  const spaceIdx = raw.indexOf(" ");
  if (spaceIdx > 0) {
    const numPart = raw.slice(0, spaceIdx);
    const unitPart = raw.slice(spaceIdx + 1).trim();
    const dec = parseDecimal(numPart);
    if (dec !== null) {
      return { dec, unit: unitPart, raw, blank: false };
    }
  }
  const dec = parseDecimal(raw);
  return { dec, unit: "", raw, blank: false };
}

/** Normalize two ExactDecimals to a common scale. */
function align(a: ExactDecimal, b: ExactDecimal): [bigint, bigint, number] {
  if (a.scale === b.scale) return [a.coef, b.coef, a.scale];
  if (a.scale < b.scale) {
    return [a.coef * pow10(b.scale - a.scale), b.coef, b.scale];
  }
  return [a.coef, b.coef * pow10(a.scale - b.scale), a.scale];
}

/** Exact decimal comparison: -1 if a < b, 0 if equal, 1 if a > b. */
export function compareDecimal(a: ExactDecimal, b: ExactDecimal): -1 | 0 | 1 {
  const [ac, bc] = align(a, b);
  if (ac < bc) return -1;
  if (ac > bc) return 1;
  return 0;
}

/** Compare two canonical amount strings exactly for table sorting (blanks sort last). */
export function compareAmounts(a: unknown, b: unknown): number {
  const pa = parseAmount(a);
  const pb = parseAmount(b);
  if (pa.blank && pb.blank) return 0;
  if (pa.blank) return 1;
  if (pb.blank) return -1;
  if (pa.dec && pb.dec) return compareDecimal(pa.dec, pb.dec);
  return pa.raw.localeCompare(pb.raw);
}

/** Exact decimal addition. */
export function addDecimal(a: ExactDecimal, b: ExactDecimal): ExactDecimal {
  const [ac, bc, scale] = align(a, b);
  return { coef: ac + bc, scale };
}

/** Exact decimal subtraction (a - b). */
export function subDecimal(a: ExactDecimal, b: ExactDecimal): ExactDecimal {
  const [ac, bc, scale] = align(a, b);
  return { coef: ac - bc, scale };
}

/**
 * Round an ExactDecimal to `targetScale` fractional digits using half-to-even
 * (spec 03 §2 presentation rounding rule).
 */
export function roundHalfEven(d: ExactDecimal, targetScale: number): ExactDecimal {
  if (targetScale < 0) targetScale = 0;
  if (d.scale === targetScale) return d;
  if (d.scale < targetScale) {
    return { coef: d.coef * pow10(targetScale - d.scale), scale: targetScale };
  }
  const diff = d.scale - targetScale;
  const divisor = pow10(diff);
  const neg = d.coef < 0n;
  const abs = neg ? -d.coef : d.coef;
  const q = abs / divisor;
  const r = abs % divisor;
  const half = divisor / 2n;
  let rounded = q;
  if (r > half || (r === half && q % 2n === 1n)) {
    rounded = q + 1n;
  }
  return { coef: neg && rounded !== 0n ? -rounded : rounded, scale: targetScale };
}

/** Shift decimal point left by scale power (units=0, thousands=3, millions=6, billions=9). */
export function scaleShift(mode: ScaleMode | undefined): number {
  switch (mode) {
    case "thousands":
      return 3;
    case "millions":
      return 6;
    case "billions":
      return 9;
    default:
      return 0;
  }
}

/** Human label for scaled header, e.g. "USD thousands" (ui_components_spec §5.2). */
export function scaleHeaderLabel(unit: string, mode: ScaleMode | undefined): string {
  if (!mode || mode === "units") return unit;
  return unit ? `${unit} ${mode}` : mode;
}

/**
 * Scale an ExactDecimal by shifting its decimal point and rounding half-even.
 * Defaults to 2 decimal places when scaled (`thousands`, `millions`, `billions`).
 */
export function scaleDecimal(d: ExactDecimal, mode: ScaleMode, decimals?: number): ExactDecimal {
  const shift = scaleShift(mode);
  const shifted: ExactDecimal = { coef: d.coef, scale: d.scale + shift };
  if (decimals !== undefined) {
    return roundHalfEven(shifted, decimals);
  }
  if (shift === 0) {
    return shifted;
  }
  return roundHalfEven(shifted, 2);
}

/** Convert an ExactDecimal to canonical ungrouped string (e.g. "-1234.50"). */
export function decimalToString(d: ExactDecimal): string {
  const neg = d.coef < 0n;
  const abs = neg ? -d.coef : d.coef;
  const s = abs.toString();
  let out: string;
  if (d.scale === 0) {
    out = s;
  } else if (s.length <= d.scale) {
    out = "0." + "0".repeat(d.scale - s.length) + s;
  } else {
    const split = s.length - d.scale;
    out = s.slice(0, split) + "." + s.slice(split);
  }
  return neg ? "-" + out : out;
}

/** Insert thousands grouping commas into an unsigned integer digit string. */
function groupDigits(intDigits: string): string {
  let out = "";
  let count = 0;
  for (let i = intDigits.length - 1; i >= 0; i--) {
    if (count > 0 && count % 3 === 0) out = "," + out;
    out = intDigits[i] + out;
    count++;
  }
  return out;
}

/**
 * Format an ExactDecimal with grouping, sign style (`minus` or `parens`), scaling,
 * and half-even rounding — purely as string/BigInt operations.
 */
export function formatDecimal(d: ExactDecimal, opts: FormatOptions = {}): string {
  const scaled = scaleDecimal(d, opts.scale ?? "units", opts.decimals);
  const neg = scaled.coef < 0n;
  const abs: ExactDecimal = { coef: neg ? -scaled.coef : scaled.coef, scale: scaled.scale };
  const raw = decimalToString(abs);
  const dot = raw.indexOf(".");
  const intPart = dot >= 0 ? raw.slice(0, dot) : raw;
  const fracPart = dot >= 0 ? raw.slice(dot) : "";
  const grouped = groupDigits(intPart) + fracPart;
  if (!neg) return grouped;
  return (opts.signStyle ?? "minus") === "parens" ? `(${grouped})` : `-${grouped}`;
}

/** True when a unit text is an ISO currency ("USD") or per-unit currency ("USD/seat"). */
function isCurrencyUnit(unit: string): boolean {
  return /^[A-Z]{3}(?:\/.+)?$/.test(unit);
}

/**
 * Format a decimal ratio (e.g. "0.441860465116279070") as a percentage ("44.19%")
 * using pure BigInt scaling (× 100) and half-even rounding to `decimals` (default 2).
 */
export function formatPercentRatio(value: unknown, signStyle: SignStyle = "minus", decimals = 2): string {
  const parsed = parseAmount(value);
  if (parsed.blank) return "";
  if (!parsed.dec) return parsed.raw;
  if (parsed.unit === "%") {
    return `${formatDecimal(parsed.dec, { signStyle, decimals })}%`;
  }
  // Multiply by 100 by decreasing scale by 2 (or multiplying coef by 10^(2-scale)).
  const shifted: ExactDecimal =
    parsed.dec.scale >= 2
      ? { coef: parsed.dec.coef, scale: parsed.dec.scale - 2 }
      : { coef: parsed.dec.coef * pow10(2 - parsed.dec.scale), scale: 0 };
  return `${formatDecimal(shifted, { signStyle, decimals })}%`;
}

/**
 * Format a canonical amount string from ftern for display.
 * Defaults to 2 decimal places (2dp, half-even) for currencies, percentages, unitless numbers,
 * and scaled values while keeping exact precision on hover and copy.
 * Blanks return `""` (never `"0"` or `"-"`).
 */
export function formatAmount(value: unknown, opts: FormatOptions = {}): string {
  const parsed = parseAmount(value);
  if (parsed.blank) return "";
  if (!parsed.dec) return parsed.raw;
  const scaled = opts.scale !== undefined && opts.scale !== "units";
  const defaultDecimals =
    opts.decimals !== undefined
      ? opts.decimals
      : scaled || isCurrencyUnit(parsed.unit) || parsed.unit === "%" || parsed.unit === ""
        ? 2
        : parsed.dec.scale > 0
          ? 2
          : 0;
  const formatted = formatDecimal(parsed.dec, { ...opts, decimals: defaultDecimals });
  const includeUnit = opts.includeUnit ?? true;
  if (!includeUnit || !parsed.unit) return formatted;
  if (parsed.unit === "%") return `${formatted}%`;
  return `${formatted} ${parsed.unit}`;
}

export interface TieResult {
  ok: boolean;
  sum: string;
  expected: string;
  diff: string;
  unit: string;
}

/**
 * Exact tie check for charts whose plotted parts must equal an engine total
 * (waterfall, stacked bars; ui_components_spec §5.3).
 *
 * Uses pure BigInt decimal arithmetic — zero floating point.
 * Any currency/unit mismatch or unparseable amount fails the tie check.
 */
export function checkTie(parts: ReadonlyArray<unknown>, expectedTotal: unknown): TieResult {
  const exp = parseAmount(expectedTotal);
  if (exp.blank || !exp.dec) {
    return { ok: false, sum: "", expected: exp.raw, diff: "", unit: exp.unit };
  }
  let acc: ExactDecimal = { coef: 0n, scale: exp.dec.scale };
  for (const p of parts) {
    const pa = parseAmount(p);
    if (pa.blank) continue;
    if (!pa.dec) {
      return { ok: false, sum: decimalToString(acc), expected: exp.raw, diff: "NaN", unit: exp.unit };
    }
    if (exp.unit && pa.unit && pa.unit !== exp.unit) {
      return { ok: false, sum: decimalToString(acc), expected: exp.raw, diff: "UNIT_MISMATCH", unit: exp.unit };
    }
    acc = addDecimal(acc, pa.dec);
  }
  const diff = subDecimal(acc, exp.dec);
  const ok = diff.coef === 0n;
  return {
    ok,
    sum: decimalToString(acc),
    expected: decimalToString(exp.dec),
    diff: decimalToString(diff),
    unit: exp.unit,
  };
}

/**
 * Convert an ExactDecimal to a JS number ONLY for pixel geometry (SVG bar heights, axis layout).
 * Never used for displayed labels, tooltips, totals, sorting, or tie checks (ui_components_spec §5.3).
 */
export function toGeometryNumber(value: unknown): number {
  const parsed = parseAmount(value);
  if (!parsed.dec) return 0;
  return Number(decimalToString(parsed.dec));
}

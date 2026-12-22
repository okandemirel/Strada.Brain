// Vectors for what an independent check of sb-js found. A second script with its own seed, so
// that `vectors.json` keeps its cases. SB_REVIEW_SEED records a held-out set.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const out = recorder("sb-js-review");
const next = random(Number(process.env.SB_REVIEW_SEED ?? 4242_2026));
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const times = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
const char = String.fromCodePoint;

// --- localeCompare over Han ----------------------------------------------------------------------
const compare = (name: string, a: string, b: string) =>
  out.case(name, "locale_compare", [a, b], () => Math.sign(a.localeCompare(b)));
[["蒸", "蒷"], ["墨", "黑"], ["⺥", "⺦"], ["𣝳", "𠎘"], ["一", "⼀"], ["一", "⺀"], ["⺥", "爫"], ["⺥", "爪"], ["豈", "豈"],
  ["娄", "泵"], ["巡", "一"], ["㍻", "平成"], ["㋀", "1月"], ["漢", "a"], ["漢", "ア"], ["一a", "⼀A"], ["é蒸", "e蒷"], ["蒸é", "蒸e"],
].forEach(([a, b], i) => compare(`han found ${i}`, a!, b!));
const RANGES: Array<[number, number]> = [[0x4e00, 0x9fff], [0x4e00, 0x9fff], [0x4e00, 0x9fff], [0x3400, 0x4dbf],
  [0x20000, 0x2a6df], [0x2a700, 0x2ee5d], [0x30000, 0x33479], [0x2e80, 0x2ef3], [0x2f00, 0x2fd5], [0xf900, 0xfad9],
  [0x2f800, 0x2fa1d], [0x3200, 0x33ff], [0x1f200, 0x1f2ff]];
const han = () => {
  const [low, high] = pick(RANGES);
  return char(low + int(high - low + 1));
};
const EXTRA = ["", "a", "A", "1", " ", "-", ".", "é", "e", "ア", "あ", "한", "。", "々", "〇", "\u0301", "\u{fe00}"];
const mixed = () => times(1 + int(4), () => (next() < 0.6 ? han() : pick(EXTRA))).join("");
times(4000, (i) => compare(`han pair ${i}`, han(), han()));
times(2000, (i) => {
  const a = mixed();
  const b = next() < 0.5 ? a.replace(/./u, () => (next() < 0.5 ? han() : pick(EXTRA))) : mixed();
  compare(`han mixed ${i}`, a, b);
});
// A radical or compatibility form against the ideographs it stands next to.
times(1500, (i) => {
  const form = char(pick([0x2e80, 0x2f00, 0xf900]) + int(0xd0));
  const plain = form.normalize("NFKD");
  compare(`han form ${i}`, pick([form, `a${form}`, `${form}a`]), pick([plain, `a${plain}`, `${plain}a`, `${plain}A`, han()]));
});

// --- Turkish lower case --------------------------------------------------------------------------
let mark = 0;
for (let c = 0; c < 0x20000; c++) {
  const s = char(c);
  if (!/\p{M}/u.test(s)) continue;
  const text = `I${s}\u0307`;
  out.case(`turkish mark ${mark++}`, "lower_tr", text, () => text.toLocaleLowerCase("tr"));
}

// --- Numbers past 2^53 ----------------------------------------------------------------------------
const DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz";
const digits = (radix: number, length: number) =>
  times(length, () => DIGITS[next() < 0.2 ? pick([0, radix - 1]) : int(radix)]).join("");
[["9vsh735e5v3sazhk", 36], ["0x549abe9a46ccd2a5a79e2575853a9119c", 16], ["1".repeat(1100), 2], ["f".repeat(300), 16],
  ["1" + "0".repeat(52) + "1", 2], ["1" + "0".repeat(51) + "11", 2], ["1" + "0".repeat(52) + "1" + "0".repeat(20) + "1", 2],
].forEach(([s, radix], i) => out.case(`parseInt found ${i}`, "parse_int", [s, radix], () => parseInt(s as string, radix as number)));
times(1500, (i) => {
  const radix = pick([2, 3, 4, 5, 7, 8, 9, 11, 16, 29, 32, 36, 2 + int(35)]);
  const s = pick(["", "-"]) + digits(radix, 8 + int(pick([20, 60, 200])));
  out.case(`parseInt long ${i}`, "parse_int", [s, radix], () => parseInt(s, radix));
});
times(600, (i) => {
  const [prefix, radix] = pick([["0x", 16], ["0X", 16], ["0o", 8], ["0b", 2]] as const);
  const s = prefix + digits(radix, 1 + int(pick([20, 60, 320])));
  out.case(`Number long ${i}`, "to_number", s, () => Number(s));
});
[[9007199254741122, 29], [2 ** 53, 3], [-(2 ** 62), 7], [1e18, 36]].forEach(([n, radix], i) =>
  out.case(`radix found ${i}`, "to_radix", [n, radix], () => n!.toString(radix)),
);
times(1500, (i) => {
  // Whole doubles an i64 holds.
  const n = pick([1, -1]) * (2 ** (50 + int(12)) + Math.floor(next() * 2 ** 50) * 2 ** int(12));
  const radix = 2 + int(35);
  out.case(`radix large ${i}`, "to_radix", [n, radix], () => n.toString(radix));
});

// --- Duplicate group names ------------------------------------------------------------------------
const regex = (name: string, source: string, flags: string) =>
  out.case(name, "regex_new", [source, flags], () => {
    new RegExp(source, flags);
    return true;
  });
["(?<a>(?<a>x)|y)", "(?<a>(?<b>(?<a>K))|(?<b>y))", "(?<n>(?<n>)", "(?<ü>(?<ü>){1,0}", "(?<a>(?<a>", "(?<a>x)(?<a>y",
  "(?<a>x)(?<a>y)(", "(?<a>x)|(?<a>y)", "(?<a>x)(?<a>y)", "(?:(?<a>x)|(?<a>y))\\k<a>", "(?<a>(?:(?<a>x)|y))",
].forEach((s, i) => ["", "u"].forEach((f) => regex(`duplicate found ${i} ${f}`, s, f)));
const PIECES = ["(?<a>", "(?<a>", "(?<b>", "(?:", "(", ")", ")", ")", "|", "x", "{1,0}", "{2}", "[", "\\k<a>"];
times(1500, (i) => regex(`duplicate ${i}`, times(2 + int(7), () => pick(PIECES)).join(""), pick(["", "u"])));

// --- JSON at the depth limit ----------------------------------------------------------------------
const nested = (depth: number, inner: string) => "[".repeat(depth) + inner + "]".repeat(depth);
const reparsed = (t: string) => () => JSON.stringify(JSON.parse(t));
[["empty array", nested(4999, "[]")], ["empty object", nested(4999, "{}")], ["scalar", nested(5000, "1")],
  ["objects", '{"a":'.repeat(5000) + "1" + "}".repeat(5000)]].forEach(([name, t]) =>
  out.case(`json depth 5000 ${name}`, "parse", t, reparsed(t!)),
);

// --- Date.parse ----------------------------------------------------------------------------------
const date = (name: string, s: string) => out.case(name, "date_parse", ["Europe/Istanbul", s], () => Date.parse(s));
process.env.TZ = "Europe/Istanbul";
const BASES = ["2020-01-01", "2020-01-01T00:00:00Z", "1 Jan 2020 00:00", "000059", "", "2020", "Dec 5 (x) 2026"];
BASES.forEach((base, i) =>
  [...base, ""].forEach((_, at) => date(`date nul ${i} ${at}`, `${base.slice(0, at)}\u0000${base.slice(at)}`)),
);
date("date nul found", "2020-01-01\u0000x");
let offset = 0;
for (const sign of ["+", "-"]) {
  for (let hh = 0; hh < 100; hh++) {
    for (const mm of ["00", "01", "59", "60", "99"]) {
      const four = `${String(hh).padStart(2, "0")}${mm}`;
      date(`date offset ${offset++}`, `2020-01-01T00:00${sign}${four}`);
      date(`date offset legacy ${offset++}`, `1 Jan 2020 00:00 GMT${sign}${four}`);
    }
  }
}
["1193047:00", "1193046:00", "596523:00", "596524:00", "2386093:59", "999999999:00", "24:00", "99:99", "100", "12345"].forEach(
  (hours, i) => ["+", "-"].forEach((sign) => date(`date huge offset ${i} ${sign}`, `1 Jan 2020 00:00 GMT${sign}${hours}`)),
);
const SPACES = [" ", "\t", "\u00a0", "\u2028", "\u2029", "\ufeff", "\u2003", "\n"];
["0 \u2028", "\u00a0\u20280"].forEach((s, i) => date(`date space found ${i}`, s));
times(3000, (i) => {
  const space = () => times(int(3), () => pick(SPACES)).join("");
  const parts = times(1 + int(5), () => pick(["0", "5", "2020", "Dec", "Mon", "x", ":", "-", "+", "(", ")", ".", "Z", "GMT", "pm"]));
  date(`date space ${i}`, space() + parts.map((p) => p + space()).join(""));
});

// --- Dates that were not made by `new Date` ------------------------------------------------------
[Infinity, -Infinity, NaN, 1e300, -1e300, 8.64e15, 8.64e15 + 1, -8.64e15 - 1, 1.5, -1.5, 0.9, -0.9, -0].forEach((t, i) => {
  out.case(`raw toISOString ${i}`, "to_iso_raw", t, () => new Date(t).toISOString());
  const fields = (d: Date, utc: boolean) =>
    utc
      ? [d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds()]
      : [d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds()];
  out.case(`raw utc fields ${i}`, "utc_fields_raw", t, () => fields(new Date(t), true));
  out.case(`raw local fields ${i}`, "local_fields_raw", ["Europe/Istanbul", t], () => fields(new Date(t), false));
});

out.write();

// The oracle of sb-js: there is no TypeScript file behind these, the original is Node itself.
// Every vector is made from a seed, so a new recording gives the same file on the same Node.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const out = recorder("sb-js");
const next = random(20261222);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const times = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

/** What Node writes when it turns a string into UTF-8. */
const written = (s: string) => Buffer.from(s, "utf8").toString("utf8");

const ALPHABET = [
  "a", "b", "z", "A", "I", "İ", "i", "ı", "ş", "Ş", "ö", "é", "e\u0301", "ß", "0", "1", "9", " ", "  ", "\t", "\n",
  "\r", "\u00a0", "\u0085", "\u2028", "\ufeff", "\u200b", "-", "_", ".", ",", "'", '"', "\\", "/", "😀", "👨‍👩‍👧", "𝔸",
  "中", "文", "\ue000", "\uffff", "Σ", "ς", "Ω", "\u0307", "\u0323", "#", "(", ")", "{", "}", "[", "]", ":", "~",
];
const text = (max = 12) => times(int(max), () => pick(ALPHABET)).join("");
/** Like `text`, with surrogates cut loose. */
const rough = (max = 10) =>
  times(int(max), () => (next() < 0.15 ? String.fromCharCode(0xd800 + int(0x800)) : pick(ALPHABET))).join("");
const position = () => pick([0, 1, 2, 3, 5, 8, 13, -1, -2, -3, -7, -100, 100, int(20) - 6]);
const maybe = <T>(v: T) => (next() < 0.3 ? null : v);

// --- UTF-16 positions --------------------------------------------------------------------------
times(150, (i) => {
  const s = text(16);
  out.case(`len ${i}`, "len16", s, () => s.length);
});
times(600, (i) => {
  const [s, start, end] = [text(), position(), maybe(position())];
  out.case(`slice ${i}`, "slice16", [s, start, end], () => written(s.slice(start, end ?? undefined)));
  out.case(`substring ${i}`, "substring16", [s, start, end], () => written(s.substring(start, end ?? undefined)));
  const js = rough();
  out.case(`jsstring slice ${i}`, "js_slice", [js, start, end], () => js.slice(start, end ?? undefined));
  out.case(`jsstring substring ${i}`, "js_substring", [js, start, end], () => js.substring(start, end ?? undefined));
});
times(400, (i) => {
  const s = text(16);
  const needle = next() < 0.6 && s.length > 0 ? written(s.slice(int(s.length), int(s.length) + 1 + int(3))) : text(3);
  if (needle.includes("\ufffd")) return;
  const from = position();
  out.case(`indexOf ${i}`, "index_of", [s, needle, from], () => s.indexOf(needle, from));
  const back = maybe(position());
  out.case(`lastIndexOf ${i}`, "last_index_of", [s, needle, back], () =>
    back === null ? s.lastIndexOf(needle) : s.lastIndexOf(needle, back),
  );
  const at = int(20);
  out.case(`charCodeAt ${i}`, "char_code_at", [s, at], () => (at < s.length ? s.charCodeAt(at) : null));
});
times(600, (i) => {
  const a = text(5);
  const b = next() < 0.4 ? a + text(3) : text(5);
  out.case(`compare ${i}`, "cmp16", [a, b], () => (a < b ? -1 : a > b ? 1 : 0));
  out.case(`localeCompare ${i}`, "locale_compare", [a, b], () => Math.sign(a.localeCompare(b)));
});
const NAMES = ["a", "A", "b", "a1", "a10", "a2", "a_b", "a-b", "a.b", "ab", "Ab", "aB", "_a", ".a", "-a", "1", "10", "2",
  "şema", "sema", "SEMA", "Şema", "ig", "ığ", "İg", "Ig", "é", "e", "f", "Strada.Core", "strada_core", "strada-core", ""];
NAMES.forEach((a, i) =>
  NAMES.forEach((b, j) => out.case(`names ${i} ${j}`, "locale_compare", [a, b], () => Math.sign(a.localeCompare(b)))),
);
times(300, (i) => {
  const s = text(8);
  out.case(`trim ${i}`, "trim", s, () => s.trim());
  out.case(`trimStart ${i}`, "trim_start", s, () => s.trimStart());
  out.case(`trimEnd ${i}`, "trim_end", s, () => s.trimEnd());
});
times(400, (i) => {
  const s = times(int(8), () => pick(["I", "İ", "i", "ı", "\u0307", "\u0323", "\u0301", "A", "Ş", "Σ", " ", "x"])).join("");
  out.case(`turkish lower ${i}`, "lower_tr", s, () => s.toLocaleLowerCase("tr"));
});

// --- Numbers -----------------------------------------------------------------------------------
const view = new DataView(new ArrayBuffer(8));
const anyDouble = () => {
  view.setUint32(0, int(0x100000000));
  view.setUint32(4, int(0x100000000));
  return view.getFloat64(0);
};
const SPECIAL = [0, -0, 1, -1, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5, 1.25, 1.005, 0.1 + 0.2, 1e21, 1e20, 123e-20, 1e-6, 1e-7,
  5e-324, 1.7976931348623157e308, 9007199254740991, 9007199254740993, -9007199254740991, 4294967295, 100, 1000, 999.9995,
  0.0005, -0.0005, -0.0001, 1.0005, 2.0005, 1234567.891, 999999.9999, -1234.5678, NaN, Infinity, -Infinity, 0.49999999999999994];
const someNumber = () =>
  pick([
    () => pick(SPECIAL),
    anyDouble,
    () => int(2000) - 1000,
    () => (int(2_000_000) - 1_000_000) / pick([8, 16, 100, 1000, 10000]),
    () => next() * 10 ** (int(30) - 10),
    () => Math.floor(next() * 10 ** int(19)),
  ])();
[...SPECIAL, ...times(1500, someNumber)].forEach((n, i) => {
  out.case(`string ${i}`, "number_to_string", n, () => String(n));
  const digits = pick([0, 0, 1, 2, 2, 3, 4, 6, 10, 20, int(101)]);
  out.case(`toFixed ${i}`, "to_fixed", [n, digits], () => n.toFixed(digits));
  out.case(`toLocaleString ${i}`, "to_locale_string", n, () => n.toLocaleString("en-US"));
  out.case(`round ${i}`, "round", n, () => Math.round(n));
});
out.case("toFixed past 100", "to_fixed", [1, 101], () => (1).toFixed(101));
times(200, (i) => {
  const n = next() < 0.5 ? int(1_000_000) - 500_000 : Math.floor(next() * 2 ** int(53));
  const radix = pick([2, 8, 10, 16, 36, 36, 1, 37]);
  out.case(`radix ${i}`, "to_radix", [n, radix], () => n.toString(radix));
});
const NUMERIC = ["", " ", "\t", "\u00a0", "\ufeff", "-", "+", "0", "1", "7", "9", "12", "000", ".", "e", "E", "x", "X",
  "0x", "0b", "0o", "a", "f", "F", "g", "z", "_", ",", "Infinity", "NaN", "n", "1e", "e+", "e-5", "300", "%", "px", "\n"];
const numeric = () => times(1 + int(5), () => pick(NUMERIC)).join("");
["", "0", "-0", "0x1F", "  42px", "-0x10", "1e400", "-1e400", ".5", "5.", "-.e1", "Infinityx", "0b101", "0o17",
  "123456789012345678901234567890", "0xfffffffffffffffff", "1_000", " 12 ", "+-1", "--1", "08", "1.2.3",
  ...times(1200, numeric)].forEach((s, i) => {
  const radix = pick([0, 0, 10, 10, 16, 2, 8, 36, 1, 37]);
  out.case(`parseInt ${i}`, "parse_int", [s, radix], () => parseInt(s, radix || undefined));
  out.case(`parseFloat ${i}`, "parse_float", s, () => parseFloat(s));
  out.case(`Number ${i}`, "to_number", s, () => Number(s));
});

// --- JSON --------------------------------------------------------------------------------------
const KEYS = ["a", "b", "z", "10", "2", "1", "0", "01", "-1", "4294967294", "4294967295", "1.5", "", "__proto__",
  "constructor", "length", "ı", "😀", "\ud800", 'q"', "k\\", "\n"];
/** A value as the Rust side builds it: objects keep the order their keys were added in. */
type Spec = unknown;
function spec(depth: number): [Spec, unknown] {
  const kind = int(depth > 3 ? 8 : 12);
  if (kind === 0) return [null, null];
  if (kind === 1) {
    const b = next() < 0.5;
    return [b, b];
  }
  if (kind <= 3) {
    const n = someNumber();
    return [n, n];
  }
  if (kind <= 6) {
    const s = next() < 0.5 ? rough() : text() + pick(["", "\u0000", "\u001f", "\u007f", "\b", "\f", "\u2029"]);
    return [s, s];
  }
  if (kind === 7) return [undefined, undefined];
  if (kind <= 9) {
    const items = times(int(4), () => spec(depth + 1));
    return [items.map((x) => x[0]), items.map((x) => x[1])];
  }
  const entries: Array<[string, Spec]> = [];
  const object: Record<string, unknown> = {};
  times(int(6), () => {
    const key = pick(KEYS);
    const [s, value] = spec(depth + 1);
    entries.push([key, s]);
    Object.defineProperty(object, key, { value, enumerable: true, writable: true, configurable: true });
  });
  return [{ $obj: entries }, object];
}
times(1500, (i) => {
  const [s, value] = spec(0);
  const indent = pick(["", "", "  ", "  ", "\t", "0123456789abc", "😀"]);
  out.case(`stringify ${i}`, "stringify", [s, indent], () => JSON.stringify(value, null, indent) ?? "undefined");
});

const reparsed = (t: string) => () => JSON.stringify(JSON.parse(t));
const WRONG = [
  "", " ", "{", "}", "[", "]", "[1,]", '{"a":1,}', "tru", "fals", "nul", '"abc', "1 2", "{a:1}", "01", "-", "-01", "1.",
  "1e", "1e+", '"\\x"', '"\n"', "[1 2]", '{"a" 1}', '{"a":1 "b"}', '{"a":1,', '{"a":', '{"a"', '{"', "NaN", "Infinity",
  "-Infinity", "undefined", "[object Object]", " NaN", "Object", ".5", "+1", "'a'", "\ufeff{}", "\u00a0", "\ud800",
  '"\\u12G4"', '"\\u123', '"ab\\u', '"ab\\', "trux", 'fals"', "nul1", "{}{}", "nullx", "{1:2}", '{"a":1,2}', "[,1]",
  "[1,,2]", '{"a":01}', '{"a":-}', "[0x10]", "{,}", "{]", "[}", '{"a",1}', '["a":1]', "  {  ",
  "abcdefghijklmnopqrstuvwxyz0123456789", '{\n\r\n  "a": 1,\r  "b": 2,,}', '["😀😀😀😀😀", x, 111111111111111111]',
  "x".repeat(19), "x".repeat(20), "x".repeat(21), "x".repeat(22),
];
WRONG.forEach((t, i) => out.case(`parse fixed ${i}`, "parse", t, reparsed(t)));
times(41, (at) => {
  const t = `[${"1,".repeat(30)}`.slice(0, at) + "?" + ",1".repeat(10);
  out.case(`parse context at ${at}`, "parse", t, reparsed(t));
});
const DEBRIS = ['"', "\\", "{", "}", "[", "]", ",", ":", " ", "\n", "0", "1", "-", ".", "e", "t", "n", "u", "x", "\u0001", "😀"];
times(2500, (i) => {
  let t = JSON.stringify(spec(0)[1], null, pick([0, 0, 2])) ?? "null";
  times(pick([0, 1, 1, 1, 2, 3]), () => {
    const at = int(t.length + 1);
    const cut = pick([0, 1, 1, 2, 5]);
    t = t.slice(0, at) + (next() < 0.7 ? pick(DEBRIS) : "") + t.slice(at + cut);
  });
  out.case(`parse ${i}`, "parse", t, reparsed(t));
});
for (const depth of [100, 4000]) {
  const t = "[".repeat(depth) + "]".repeat(depth);
  out.case(`parse ${depth} deep`, "parse", t, reparsed(t));
}
// Node 26 writes any depth without indentation and throws with it; Rust refuses both past
// MAX_DEPTH (a value that deep cannot be dropped).
out.case("stringify too deep", "stringify_deep", 100_000, () => {
  let v: unknown[] = [];
  for (let i = 0; i < 100_000; i++) v = [v];
  return JSON.stringify(v, null, 1);
});

["é", "ÿ", "Ā", "ş", "😀", " ", "0", "\n", "x"].forEach((c, i) => {
  for (const [j, t] of [`"\\${c}"`, `{"\\${c}":1}`, `"abc\\${c}`].entries()) {
    out.case(`parse escape ${i} ${j}`, "parse", t, reparsed(t));
  }
});

// --- Sort --------------------------------------------------------------------------------------
const COMPARATORS: Record<string, (a: number, b: number) => number> = {
  difference: (a, b) => a - b,
  "never zero": (a, b) => (a > b ? 1 : -1),
  "only greater": (a, b) => (a > b ? 1 : 0),
  nan: (a, b) => (a % 5 === 0 || b % 5 === 0 ? NaN : a - b),
  contradicting: (a, b) => ((a * 7 + b * 13) % 3) - 1,
};
times(500, (i) => {
  const size = pick([0, 1, 2, 3, 5, 10, 22, 23, 64, 65, 200, int(60), int(60)]);
  const shape = pick(["random", "few values", "runs"]);
  const items = times(size, (k) =>
    shape === "random" ? int(1000) : shape === "few values" ? int(4) : (k % 17) * pick([1, 1, 1, -1]),
  );
  const how = pick(Object.keys(COMPARATORS));
  out.case(`sort ${i} ${how}`, "sort", [how, items], () =>
    items
      .map((value, id) => [value, id] as const)
      .sort((a, b) => COMPARATORS[how]!(a[0], b[0]))
      .map(([, id]) => id),
  );
});
times(3, (i) => {
  const items = times(3000, (k) => (i === 0 ? int(100) : i === 1 ? (k < 1500 ? k : 3000 - k) : int(3)));
  out.case(`sort large ${i}`, "sort", ["never zero", items], () =>
    items
      .map((value, id) => [value, id] as const)
      .sort((a, b) => COMPARATORS["never zero"]!(a[0], b[0]))
      .map(([, id]) => id),
  );
});

// --- Dates -------------------------------------------------------------------------------------
const ZONES = ["UTC", "Europe/Istanbul", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe", "America/Santiago"];
const inZone = <T>(zone: string, run: () => T): T => {
  const before = process.env.TZ;
  process.env.TZ = zone;
  try {
    return run();
  } finally {
    process.env.TZ = before;
  }
};
const time = () =>
  pick([
    () => Date.UTC(2020 + int(12), int(12), 1 + int(28), int(24), int(60), int(60), int(1000)),
    () => Math.floor((next() - 0.5) * 2 * 8.7e15),
    () => (next() - 0.5) * 4e12,
    () => pick([0, -1, 8.64e15, -8.64e15, 8.64e15 + 1, NaN, Infinity, -62198755200000, 253402300800000, 1.5, -1.5]),
  ])();
times(500, (i) => {
  const t = time();
  out.case(`toISOString ${i}`, "to_iso", t, () => new Date(t).toISOString());
  out.case(`utc fields ${i}`, "utc_fields", t, () => {
    const d = new Date(t);
    return [d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCHours(), d.getUTCMinutes(),
      d.getUTCSeconds(), d.getUTCMilliseconds()];
  });
  const zone = pick(ZONES);
  const local = Date.UTC(1975 + int(70), int(12), 1 + int(28), int(24), int(60), int(60));
  out.case(`local fields ${i}`, "local_fields", [zone, local], () =>
    inZone(zone, () => {
      const d = new Date(local);
      return [d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds(),
        d.getMilliseconds()];
    }),
  );
  out.case(`toLocaleTimeString ${i}`, "locale_time", [zone, local], () =>
    inZone(zone, () => new Date(local).toLocaleTimeString()),
  );
  const parts = times(1 + int(7), (k) =>
    k === 0 ? pick([1970, 2026, 0, 50, 99, 100, -1, 275760]) : pick([0, 1, 11, 12, 13, -1, 28, 31, 32, 59, 60, 1000, 2.7]),
  );
  if (parts.length > 1) {
    out.case(`Date.UTC ${i}`, "utc", parts, () => Date.UTC(...(parts as [number, number])));
  }
});

const two = (n: number) => String(n).padStart(2, "0");
const MONTHS = ["Jan", "February", "mar", "Apr", "May", "June", "Jul", "aug", "Sept", "Oct", "Nov", "December", "Mayday", "Foo"];
const DAYS = ["Mon", "Tue", "Sunday", "Pzt", "Sal"];
const ZONE_WORDS = ["", "Z", "GMT", "UTC", "ut", "EST", "PDT", "+03:00", "-0430", "GMT+0300", "GMT-8", "+5", "(TRT)", "z"];
const dateText = () => {
  const [y, mo, d, h, mi, s] = [pick([2026, 1999, 70, 5, 0, 2000, 10000]), int(14), int(34), int(26), int(62), int(62)];
  return pick([
    () => `${y}-${two(mo)}-${two(d)}`,
    () => `${String(y).padStart(4, "0")}-${two(mo)}`,
    () => `${y}-${two(mo)}-${two(d)}T${two(h)}:${two(mi)}${pick(["", `:${two(s)}`, `:${two(s)}.${int(100000)}`])}${pick(["", "Z", "+03:00", "-0800", "+24:00", "z", " Z"])}`,
    () => `${y}-${mo}-${d} ${h}:${mi}:${s}${pick(["", " ", ".123 "])}${pick(ZONE_WORDS)}`,
    () => `${pick(DAYS)} ${pick(MONTHS)} ${d} ${two(h)}:${two(mi)}:${two(s)} ${y}`,
    () => `${pick(DAYS)} ${d} ${pick(MONTHS)} ${two(h)}:${two(mi)}:${two(s)} ${y}`,
    () => `${pick(DAYS)}, ${d} ${pick(MONTHS)} ${y} ${h}:${mi} ${pick(ZONE_WORDS)}`,
    () => `${mo}/${d}/${y}${pick(["", ` ${h}:${mi} ${pick(["AM", "PM", "am", ""])}`])}`,
    () => `${pick(MONTHS)} ${d}, ${y}`,
    () => `${d}-${pick(MONTHS)}-${y}`,
    () => `${pick(MONTHS)} ${d}`,
    () => `${y}.${mo}.${d}`,
    () => `${pick(["+", "-"])}${pick(["002026", "000000", "275760", "-00001"])}-${two(mo)}-${two(d)}T00:00:00Z`,
    () => text(8),
    () => times(1 + int(9), () => pick(["2026", "12", "3", "0", " ", " ", ":", "-", "/", ".", ",", "T", "Z", "+", "(", ")",
      "Dec", "pm", "GMT", "at", "1234567890123"])).join(""),
  ])();
};
["", "0", "1", "2026", "99", "Tue Dec 22 15:50:32 2026", "Pzt 12 Eki 01:04:41 2026", "2026-12-22T15:50:32.1234567+03:00",
  "2026-12-22T24:00:00Z", "2026-12-22T24:00:01Z", "-000000-01-01T00:00:00Z", "December 22, 2026 3:05 PM",
  "x\u20280", "x\u2028 0", "Dec\u2029 5", "x\u00a00", "x\ufeff0", "Dec 5\u2028", ...times(2500, dateText)].forEach((s, i) => {
  const zone = pick(ZONES);
  out.case(`Date.parse ${i}`, "date_parse", [zone, s], () => inZone(zone, () => Date.parse(s)));
});

const ZONE_NAMES = [...Intl.supportedValuesOf("timeZone"), "UTC", "utc", "GMT", "Etc/GMT+3", "etc/gmt-14", "US/Pacific",
  "Asia/Kolkata", "EST", "PST", "IST", "ACT", "Zulu", "W-SU", "Etc/Unknown", "Factory", "Mars/Olympus", "", "+03:00",
  "+0300", "+03", "-00:00", "+24:00", "+3", "\u221203:00", "europe/istanbul", "AMERICA/NEW_YORK", "Europe/", "local"];
ZONE_NAMES.forEach((zone, i) =>
  out.case(`time zone ${i}`, "time_zone", zone, () => {
    try {
      new Intl.DateTimeFormat("en-US", { timeZone: zone });
      return true;
    } catch {
      return false;
    }
  }),
);

// --- Timers ------------------------------------------------------------------------------------
[0, 1, 0.5, 1.5, -1, 2 ** 31 - 1, 2 ** 31, 1e12, NaN, Infinity, 250, 60_000].forEach((ms, i) =>
  out.case(`timer ${i}`, "timer_delay", ms, () => {
    const timer = setTimeout(() => {}, ms);
    const delay = (timer as unknown as { _idleTimeout: number })._idleTimeout;
    clearTimeout(timer);
    return delay;
  }),
);

// --- Regular expression errors -----------------------------------------------------------------
const PIECES = ["(", ")", "[", "]", "{", "}", "*", "+", "?", "|", "^", "$", "\\", "a", "1", ",", "-", ".", "(?<n>", "(?=",
  "(?<=", "\\k<n>", "\\p{L}", "\\p{Nope}", "\\u{1F600}", "\\1", "\\c", "{2,1}"];
times(800, (i) => {
  const source = times(1 + int(6), () => pick(PIECES)).join("");
  const flags = pick(["", "g", "i", "u", "u", "gg", "q", "m", "s", "y", "d"]);
  out.case(`RegExp ${i}`, "regex_new", [source, flags], () => {
    new RegExp(source, flags);
    return true;
  });
});

out.write();

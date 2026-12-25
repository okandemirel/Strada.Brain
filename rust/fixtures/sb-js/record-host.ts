// `new URL("http://<name>").hostname`: every code point in a few places, as one digest per block,
// and names drawn from the scripts whose rules differ (marks, joiners, right to left).
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js host");
const next = random(Number(process.env.SB_SEED ?? 47));
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: T[]): T => list[int(list.length)]!;
const host = (name: string): string | null => {
  try {
    return new URL(`http://${name}`).hostname;
  } catch {
    return null;
  }
};

// FNV-1a over the UTF-8 bytes.
const digest = (text: string) => {
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) hash = Math.imul(hash ^ byte, 0x01000193) >>> 0;
  return hash.toString(16);
};
const block = (from: number) => {
  let seen = "";
  for (let code = from; code < from + 0x200; code++) {
    if (code >= 0xd800 && code < 0xe000) continue;
    const c = String.fromCodePoint(code);
    for (const name of [c, `a${c}`, `${c}a`, `\u05d0${c}`, `\u05d0${c}\u0661`, `\u0301${c}`, `a${c}\u0323`, `\u0628\u200c${c}`]) {
      seen += `${host(name) ?? "-"}\n`;
    }
  }
  return digest(seen);
};
for (let from = 0; from < 0x32400; from += 0x200) {
  record.case(`block ${from.toString(16)}`, "block", [from], () => block(from));
}
for (let from = 0xe0000; from < 0xe0400; from += 0x200) {
  record.case(`block ${from.toString(16)}`, "block", [from], () => block(from));
}

const fixed = [
  "\u1eb9\u0301", "xn--9ca45i", "\u0559/U+0558", "\u058b", "\u{107bb}", "xn---g7c.~.\u06f1",
  "a\u061d", "\u0628\u0873", "\u08c8", "a\u200db", "\u0915\u094d\u200d\u0937", "\u0628\u200c\u0628",
  "xn--", "xn--a", "XN--A-\u00e9", "xn--\u00e9", "xn--zca", "fa\u00df.example", "\u00ad", "a\u00ad.b",
  "a.\u3002b", "\uff11.\uff12", "1.\u00e9", "\u05d01", "1\u05d0", "\u05d0.1a", "-a-.\u00e9",
];
const ranges: Array<[number, number]> = [
  [0x300, 0x345], [0x5b0, 0x5ea], [0x610, 0x6ff], [0x700, 0x74f], [0x8a0, 0x8ff], [0x900, 0x97f],
  [0xf00, 0xfbc], [0x1100, 0x11ff], [0xac00, 0xad00], [0x1ab0, 0x1aff], [0x200b, 0x200f],
  [0x30, 0x39], [0x61, 0x7a], [0x2d, 0x2e], [0xe0, 0xff], [0x1ea0, 0x1ef9], [0x3040, 0x30ff],
  [0xfb1d, 0xfb4f], [0x10d40, 0x10d8f], [0x10ec0, 0x10eff], [0x11380, 0x113e2], [0x1e5d0, 0x1e5ff],
];
const drawn = () => {
  const pool = [pick(ranges), pick(ranges), pick(ranges)];
  let name = "";
  for (let left = 1 + int(6); left > 0; left--) {
    const [from, to] = pick(pool);
    name += String.fromCodePoint(from + int(to - from + 1));
  }
  const ascii = host(name);
  // The same name written out, and with one letter of it another.
  if (ascii?.startsWith("xn--") && next() < 0.5) {
    if (next() < 0.5) return ascii.toUpperCase();
    const at = 4 + int(ascii.length - 4);
    return ascii.slice(0, at) + pick([..."abz09-"]) + ascii.slice(at + 1);
  }
  return name;
};
for (const [i, name] of [...fixed, ...Array.from({ length: 3000 }, drawn)].entries()) {
  record.case(`name ${i}`, "host", [name], () => host(name));
}

// The longest name taken, written as a repeated letter: before, letter, times.
for (const before of ["", "A", "\u00e9.", "%61", "xn--zca."]) {
  for (const letter of ["a", "\u00e9"]) {
    for (const times of [8188, 8192, 16374, 16376, 16380, 16381, 16382, 16383, 16384, 16385]) {
      record.case(`long ${before} ${letter} ${times}`, "long", [before, letter, times], () => {
        const out = host(before + letter.repeat(times));
        return out === null ? null : [out.length, digest(out)];
      });
    }
  }
}
record.write();

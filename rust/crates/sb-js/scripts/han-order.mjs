#!/usr/bin/env node
// Writes `src/collate/han.bin`: the order Node's root collation gives the Han ideographs (by
// radical and stroke), which the compiled ICU4X data does not have (it orders them by code point).
// Run it again when Node's Unicode or CLDR version changes: `node scripts/han-order.mjs`.
//
// Layout, little endian: u32 ideograph count, u32 variant count, then three bytes a code point:
// the ideographs in collation order, then for each variant (a radical, a compatibility or an
// enclosed form whose primary weights are those of ideographs) its code point, the number of
// code points it stands for, and those.
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const full = new Intl.Collator("en-US");
const base = new Intl.Collator("en-US", { sensitivity: "base" });
const unified = /\p{Unified_Ideograph}/u;

const ideographs = [];
for (let c = 0; c < 0x110000; c++) {
  const s = String.fromCodePoint(c);
  if (unified.test(s)) ideographs.push(s);
}
ideographs.sort(full.compare);

/** The ideograph with the same primary weight as `s`, if there is one. */
function twin(s) {
  let low = 0;
  let high = ideographs.length - 1;
  while (low <= high) {
    const middle = (low + high) >> 1;
    const order = base.compare(s, ideographs[middle]);
    if (order === 0) return ideographs[middle];
    if (order < 0) high = middle - 1;
    else low = middle + 1;
  }
}

const variants = [];
for (let c = 0; c < 0x110000; c++) {
  if (c >= 0xd800 && c <= 0xdfff) continue;
  const s = String.fromCodePoint(c);
  if (unified.test(s) || /\p{Unassigned}|\p{Private_Use}/u.test(s)) continue;
  const parts = [...s.normalize("NFKD")];
  if (parts.some((p) => unified.test(p))) {
    // A compatibility form of one ideograph or of a word with some in it.
    const spelled = parts.join("");
    if (base.compare(s, spelled) === 0) {
      variants.push([c, parts.map((p) => p.codePointAt(0))]);
      continue;
    }
  }
  const same = twin(s);
  if (same !== undefined) variants.push([c, [same.codePointAt(0)]]);
  else if (parts.some((p) => unified.test(p))) console.error(`not placed: U+${c.toString(16)}`);
}

const bytes = [];
const three = (n) => bytes.push(n & 0xff, (n >> 8) & 0xff, (n >> 16) & 0xff);
const four = (n) => bytes.push(n & 0xff, (n >> 8) & 0xff, (n >> 16) & 0xff, (n >>> 24) & 0xff);
four(ideographs.length);
four(variants.length);
for (const s of ideographs) three(s.codePointAt(0));
for (const [c, parts] of variants) {
  three(c);
  three(parts.length);
  parts.forEach(three);
}
const out = fileURLToPath(new URL("../src/collate/han.bin", import.meta.url));
writeFileSync(out, Buffer.from(bytes));
console.log(`${ideographs.length} ideographs, ${variants.length} variants, ${bytes.length} bytes`);
console.log(`node ${process.versions.node}, ICU ${process.versions.icu}, CLDR ${process.versions.cldr}, Unicode ${process.versions.unicode}`);

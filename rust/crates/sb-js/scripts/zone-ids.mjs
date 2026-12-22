#!/usr/bin/env node
// Writes `src/date/zone_ids.rs`: what `Intl.DateTimeFormat().resolvedOptions().timeZone` says for
// a process started with `TZ` set to each zone name ICU knows, where that is not the name itself.
// Run it again when the zone data changes: `node scripts/zone-ids.mjs`.
import { readFileSync, writeFileSync } from "node:fs";

const file = (path) => new URL(path, import.meta.url);
const data = readFileSync(file("../src/date/tzdata.rs"), "utf8");
const list = data.slice(data.indexOf("static NAMES"), data.indexOf("];", data.indexOf("static NAMES")));
const names = [...list.matchAll(/\("([^"]+)", \d+\)/g)].map((m) => m[1]);

const rows = [];
for (const name of names) {
  process.env.TZ = name;
  const resolved = Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (resolved !== name) {
    const value = resolved === undefined ? "None" : `Some(${JSON.stringify(resolved)})`;
    rows.push(`    (${JSON.stringify(name)}, ${value}),`);
  }
}
writeFileSync(
  file("../src/date/zone_ids.rs"),
  `//! Written by \`scripts/zone-ids.mjs\` from Node ${process.versions.node} (ICU ${process.versions.icu}): do not edit.
//!
//! Sorted by name.

pub(super) static RESOLVED: [(&str, Option<&str>); ${rows.length}] = [
${rows.join("\n")}
];
`,
);
console.log(`${names.length} names, ${rows.length} differ`);

// The scenarios `heldout.json` holds, recorded again from their own inputs: their seed was not
// written down, and on Windows the original is asked the same ones.
import { record } from "./run.js";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const held = join(fileURLToPath(new URL(".", import.meta.url)), "heldout.json");
/** What the recorder wrote as `{ "$js": ... }`, back again. */
const walk = (value: any): any => {
  if (value !== null && typeof value === "object") {
    if (typeof value.$js === "string" && Object.keys(value).length === 1) return ({ NaN, Infinity, "-Infinity": -Infinity, "-0": -0 } as Record<string, unknown>)[value.$js];
    return Array.isArray(value) ? value.map(walk) : Object.fromEntries(Object.entries(value).map(([k, v]) => [k, walk(v)]));
  }
  return value;
};
const cases: { name: string; in: unknown }[] = walk(JSON.parse(readFixtureText(held)).cases);

await record("sb-browser/scenarios", cases.map((c) => [c.name, c.in]) as never);

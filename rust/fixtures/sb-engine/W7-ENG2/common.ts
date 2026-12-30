// What the recording scripts of W7-ENG2 share: seeded draws (W7-TURN1's) and a plain JSON view.
export { seed, next, int, pick, chance, some, maybe, soup, atCut, WORDS } from "../../sb-turn/W7-TURN1/common.js";
export { logs } from "../../sb-turn/W7-TURN1/logs.js";

/** As JSON would hold it: non-finite numbers as their names, absent members left out. */
export const plain = (v: unknown): any =>
  JSON.parse(JSON.stringify(v ?? null, (_k, n) => (typeof n === "number" && !Number.isFinite(n) ? String(n) : n)));
export const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

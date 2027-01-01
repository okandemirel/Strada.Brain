// What a recording script uses: it names each call, makes it on the original and keeps what came
// back.
import { writeFileSync } from "node:fs";

/** A value as a fixture holds it; what JSON would lose is written as `{ "$js": ... }`. */
export function encode(value) {
  if (value === undefined) return { $js: "undefined" };
  if (typeof value === "number") {
    if (Number.isNaN(value)) return { $js: "NaN" };
    if (value === Infinity) return { $js: "Infinity" };
    if (value === -Infinity) return { $js: "-Infinity" };
    if (Object.is(value, -0)) return { $js: "-0" };
    return value;
  }
  if (value === null || typeof value === "boolean" || typeof value === "string") return value;
  if (Array.isArray(value)) return Array.from(value, encode);
  if (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null) {
    const out = {};
    for (const [key, item] of Object.entries(value)) {
      Object.defineProperty(out, key, { value: encode(item), enumerable: true });
    }
    return out;
  }
  throw new TypeError(`sb-replay: cannot record a ${value.constructor?.name ?? typeof value}`);
}

const thrown = (error) => ({ name: String(error?.name), message: String(error?.message) });

/** `text` as it stands inside a JSON string. On a POSIX folder, `text` itself; a Windows one has its
 *  `\\` doubled there, so a `$T` put into (or taken out of) a JSON text needs this spelling. */
export const inJson = (text) => JSON.stringify(text).slice(1, -1);

/** `text` with the folder `dir` named `token`. Windows spells one folder several ways: inside a
 *  JSON text (once or twice), with `/`, and with either case of the drive letter. Only the folder
 *  itself is replaced; what follows it stays as the original wrote it. */
export function maskDir(text, dir, token = "$T") {
  let spellings = [dir];
  if (process.platform === "win32") {
    const cased = [dir[0].toUpperCase() + dir.slice(1), dir[0].toLowerCase() + dir.slice(1)];
    spellings = cased.flatMap((d) => [inJson(inJson(d)), inJson(d), d.replaceAll("\\", "/"), d]);
  }
  return spellings.reduce((out, spelled) => out.replaceAll(spelled, () => token), text);
}

/** Seeded numbers in [0, 1): the same cases on every run (mulberry32). */
export function random(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Freezes `Date.now` and seeds `Math.random`, for originals that stamp what they make. */
export function pin({ now, seed }) {
  if (now !== undefined) Date.now = () => now;
  if (seed !== undefined) Math.random = random(seed);
}

export function recorder(unit) {
  const cases = [];
  const names = new Set();
  const add = (name, op, input, outcome) => {
    if (names.has(name)) throw new Error(`sb-replay: two cases named ${name}`);
    names.add(name);
    cases.push(JSON.stringify({ name, op, in: encode(input), ...outcome }));
  };
  return {
    /** Records one synchronous call. */
    case(name, op, input, call) {
      let outcome;
      try {
        outcome = { ok: encode(call()) };
      } catch (error) {
        outcome = { err: thrown(error) };
      }
      add(name, op, input, outcome);
    },
    /** Records one call that returns a promise. */
    async caseAsync(name, op, input, call) {
      let outcome;
      try {
        outcome = { ok: encode(await call()) };
      } catch (error) {
        outcome = { err: thrown(error) };
      }
      add(name, op, input, outcome);
    },
    /** Writes the fixture: one case a line. */
    write(path = process.env.SB_REPLAY_OUT) {
      if (!path) throw new Error("sb-replay: run the script through record.mjs");
      writeFileSync(path, `{"unit":${JSON.stringify(unit)},"cases":[\n${cases.join(",\n")}\n]}\n`);
      console.log(`sb-replay: ${cases.length} cases -> ${path}`);
    },
  };
}

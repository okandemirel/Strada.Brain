// What the recording scripts of this unit share: a pinned clock and pinned random bytes (the
// port's test hooks pin the same), seeded choices and a folder of its own.
import nodeCrypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export const here = dirname(fileURLToPath(import.meta.url));
export const START = 1_790_000_000_000;
export const DAY = 86_400_000;
let now = START;
export const setNow = (value: number) => (now = value);
export const getNow = () => now;

const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [number]));
  }
  static now() {
    return now;
  }
} as DateConstructor;

let byte = 0xab;
export const setByte = (value: number) => (byte = value);
(nodeCrypto as any).randomUUID = () => {
  const b = Buffer.alloc(16, byte);
  b[6] = (b[6]! & 0x0f) | 0x40;
  b[8] = (b[8]! & 0x3f) | 0x80;
  const h = b.toString("hex");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};
syncBuiltinESMExports();

export const rand = random(Number(process.env.SB_SEED ?? 20261226));
export const int = (n: number) => Math.floor(rand() * n);
export const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
export const chance = (p: number) => rand() < p;
export const some = <T>(items: readonly T[], max: number): T[] =>
  Array.from({ length: int(max + 1) }, () => pick(items));

/** A value as JSON shows it: `undefined` properties gone, a `Buffer` as its bytes. */
export const plain = (value: unknown): any =>
  value === undefined
    ? undefined
    : JSON.parse(
        JSON.stringify(value, function (this: any, key, v) {
          const raw = this[key];
          return raw instanceof Uint8Array ? [...raw] : v;
        }),
      );

export function world(from?: string) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-rec2-")));
  const home = join(root, "home");
  mkdirSync(home);
  process.env.STRADA_HOME = home;
  const file = join(root, "db", "store.db");
  if (from) {
    mkdirSync(dirname(file), { recursive: true });
    copyFileSync(join(here, from), file);
  }
  return {
    root,
    file,
    clean: (text: string) => text.replaceAll(root, "$T"),
    done: () => rmSync(root, { recursive: true, force: true }),
  };
}

export const thrown = (error: any, clean: (s: string) => string) => ({
  err: { name: String(error?.name), message: clean(String(error?.message)) },
});

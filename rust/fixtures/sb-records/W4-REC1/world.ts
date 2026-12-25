// What the recording scripts of this unit share: a pinned clock and pinned random bytes, so that
// the port under test hooks makes the same ids and stamps.
import nodeCrypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export const here = dirname(fileURLToPath(import.meta.url));
export const START = 1_790_000_000_000;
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

export const BYTE = 0xab;
(nodeCrypto as any).randomUUID = () => "abababab-abab-4bab-abab-abababababab";
(nodeCrypto as any).randomBytes = (n: number) => Buffer.alloc(n, BYTE);
syncBuiltinESMExports();

export const rand = random(Number(process.env.SB_SEED ?? 20261225));
export const int = (n: number) => Math.floor(rand() * n);
export const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
export const chance = (p: number) => rand() < p;

/** A value as JSON shows it: `undefined` properties gone. */
export const plain = (value: unknown) =>
  value === undefined ? undefined : JSON.parse(JSON.stringify(value));

export function world(from?: string) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-rec1-")));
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

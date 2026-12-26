// The world a scenario runs in: one event log, a clock that only the scenario moves, and ids
// that count.
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";

export let events: string[] = [];
export const log = (line: string) => void events.push(line);
export const json = (value: unknown) =>
  JSON.stringify(value, (key, v) => (v instanceof Error ? {} : key === "timestamp" && typeof v === "string" ? "<time>" : v));

const realImmediate = setImmediate;
const START = 1_700_000_000_000;
let now = START;
let seq = 0;
const timers = new Map<number, { at: number; order: number; fn: () => void; every?: number }>();
const RealDate = Date;
let ids = 0;
let queued = 0;

export const since = () => now - START;
/** One turn of the loop. */
export const turn = () => new Promise<void>((done) => realImmediate(done));
/** Turns enough for everything that is ready, answers from the stand-ins included. */
export async function drain(): Promise<void> {
  for (let i = 0; i < 10; i++) await turn();
}

const clamp = (ms?: number) => (ms === undefined || !(ms >= 1) || ms > 2147483647 ? 1 : Math.trunc(ms));
const handle = (id: number) => ({ id, unref() { return this; }, ref() { return this; } });

export function install(): void {
  globalThis.setTimeout = ((fn: () => void, ms?: number) => {
    const id = ++seq;
    timers.set(id, { at: now + clamp(ms), order: id, fn });
    return handle(id);
  }) as never;
  globalThis.setInterval = ((fn: () => void, ms?: number) => {
    const id = ++seq;
    timers.set(id, { at: now + clamp(ms), order: id, fn, every: clamp(ms) });
    return handle(id);
  }) as never;
  const clear = ((h: { id?: number } | undefined) => {
    if (h?.id !== undefined) timers.delete(h.id);
  }) as never;
  globalThis.clearTimeout = clear;
  globalThis.clearInterval = clear;
  globalThis.Date = class extends RealDate {
    constructor(...args: unknown[]) {
      super(...((args.length ? args : [now]) as [number]));
    }
    static now() {
      return now;
    }
  } as DateConstructor;
  // The queue names each of its entries too (message-queue.ts) and finds them by it. The Rust
  // queue counts its own and nothing shows them, so those draws have a count of their own.
  crypto.randomUUID = (() => {
    const unseen = new Error().stack!.includes("message-queue.");
    return `${unseen ? `f${String(++queued).padStart(7, "0")}` : String(++ids).padStart(8, "0")}-0000-4000-8000-000000000000`;
  }) as never;
  process.uptime = () => 0;
  syncBuiltinESMExports();
  globalThis.__log = (level: string, message: string, meta?: unknown) =>
    log(`log ${level} ${message}${meta === undefined ? "" : " " + json(meta)}`);
  process.on("unhandledRejection", (reason) => log(`unhandled ${(reason as Error).message}`));
}

export function reset(): void {
  events = [];
  now = START;
  ids = 0;
  queued = 0;
  timers.clear();
}

export async function advance(ms: number): Promise<void> {
  const target = now + ms;
  await drain();
  for (;;) {
    const due = [...timers.entries()]
      .filter(([, t]) => t.at <= target)
      .sort((a, b) => a[1].at - b[1].at || a[1].order - b[1].order)[0];
    if (!due) break;
    const [id, timer] = due;
    now = Math.max(now, timer.at);
    if (timer.every) {
      timer.at = now + timer.every;
      timer.order = ++seq;
    } else {
      timers.delete(id);
    }
    timer.fn();
    await drain();
  }
  now = target;
  await drain();
}

/** Waits a scenario releases by name. */
export function gates() {
  const open = new Map<string, { resolve: () => void; reject: (e: Error) => void }>();
  return {
    wait: (name: string) => new Promise<void>((resolve, reject) => open.set(name, { resolve, reject })),
    release(name: string, fail?: string) {
      const gate = open.get(name);
      open.delete(name);
      if (fail === undefined) gate?.resolve();
      else gate?.reject(new Error(fail));
    },
    reset: () => open.clear(),
  };
}

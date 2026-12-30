// A clock the script sets, with `setTimeout`, `setInterval` and `Date` on it: timers fire in the
// order of their expiry, then of their arming.
export const BASE = Date.UTC(2091, 2, 1, 8, 0, 0);
let clock = BASE;
let armed = 0;
const timers = new Set<{ at: number; seq: number; fn: () => void; every: number }>();
const RealDate = Date;

export const now = () => clock;
export const flush = async () => { for (let i = 0; i < 60; i++) await null; };

export function install(start = BASE) {
  clock = start;
  armed = 0;
  timers.clear();
  globalThis.Date = class extends RealDate {
    constructor(...args: any[]) {
      if (args.length === 0) super(clock);
      else super(...(args as [number]));
    }
    static now() { return clock; }
  } as DateConstructor;
  const arm = (fn: () => void, ms: number, repeat: boolean) => {
    const after = Math.max(1, Math.trunc(Number.isFinite(ms) ? ms : 1));
    const timer = { at: clock + after, seq: armed++, fn, every: repeat ? after : 0, unref() { return this; } };
    timers.add(timer);
    return timer;
  };
  globalThis.setTimeout = ((fn: () => void, ms: number) => arm(fn, ms, false)) as any;
  globalThis.setInterval = ((fn: () => void, ms: number) => arm(fn, ms, true)) as any;
  globalThis.clearTimeout = ((timer: any) => { timers.delete(timer); }) as any;
  globalThis.clearInterval = globalThis.clearTimeout as any;
}

export async function advance(ms: number) {
  const end = clock + ms;
  for (;;) {
    const due = [...timers].filter((t) => t.at <= end).sort((a, b) => a.at - b.at || a.seq - b.seq)[0];
    if (!due) break;
    clock = due.at;
    if (due.every) {
      due.at = clock + due.every;
      due.seq = armed++;
    } else timers.delete(due);
    due.fn();
    await flush();
  }
  clock = end;
  await flush();
}

export function pick<T>(rnd: () => number, items: readonly T[]): T {
  return items[Math.floor(rnd() * items.length)]!;
}
export const seed = (base: number) => base + Number(process.env.SB_SEED ?? 0);
export const plain = <T>(value: T): T => (value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T));

// A clock that stands still while anything can run and jumps to the next timer when nothing can:
// `sb_rt::use_virtual_time` of the port.
const real = { setTimeout, clearTimeout, setInterval, clearInterval, now: Date.now };
type Timer = { at: number; order: number; every?: number; call: () => void };

let timers: Set<Timer> | undefined;
let now = 0;
let order = 0;

function add(call: (...args: any[]) => void, ms: unknown, args: unknown[], repeat: boolean) {
  const after = Number(ms) >= 1 && Number(ms) <= 0x7fffffff ? Math.trunc(Number(ms)) : 1;
  const timer: Timer = { at: now + after, order: order++, call: () => call(...args) };
  if (repeat) timer.every = after;
  timers!.add(timer);
  return Object.assign(timer, { unref: () => timer, ref: () => timer });
}

export function install() {
  timers = new Set();
  now = real.now();
  Date.now = () => now;
  globalThis.setTimeout = ((call: any, ms: unknown, ...args: unknown[]) => add(call, ms, args, false)) as any;
  globalThis.setInterval = ((call: any, ms: unknown, ...args: unknown[]) => add(call, ms, args, true)) as any;
  globalThis.clearTimeout = globalThis.clearInterval = ((timer: any) => void timers?.delete(timer)) as any;
}

export function remove() {
  timers = undefined;
  Date.now = real.now;
  Object.assign(globalThis, { setTimeout: real.setTimeout, setInterval: real.setInterval });
  Object.assign(globalThis, { clearTimeout: real.clearTimeout, clearInterval: real.clearInterval });
}

/** What the promise gives, the clock moved as far as that takes, but by two hours at most. */
export async function reach<T>(promise: Promise<T>): Promise<T | string> {
  if (!timers) return promise;
  let late: any;
  const limit = new Promise<string>((resolve) => (late = setTimeout(() => resolve("hangs"), 7_200_000)));
  try {
    return await run(Promise.race([promise, limit]));
  } finally {
    clearTimeout(late);
  }
}

const soonest = () => [...timers!].sort((a, b) => a.at - b.at || a.order - b.order)[0];

async function run<T>(promise: Promise<T>): Promise<T> {
  let done = false;
  const end = () => void (done = true);
  promise.then(end, end);
  while (timers && !done) {
    // The files are real, and take real time.
    for (let round = 0; round < 3 && !done; round++) {
      for (let i = 0; i < 60 && !done; i++) await new Promise((r) => setImmediate(r));
      if (!done) await new Promise((r) => real.setTimeout(r, 4));
    }
    if (done) break;
    const next = soonest();
    if (!next) throw new Error("nothing left to wait for");
    now = Math.max(now, next.at);
    // All that are due run in one turn, with what each sets off as microtasks, as in Node.
    for (let due: Timer | undefined = next; due; due = soonest()) {
      if (due.at > now) break;
      if (due.every === undefined) timers.delete(due);
      else Object.assign(due, { at: now + due.every, order: order++ });
      due.call();
      for (let i = 0; i < 300; i++) await null;
    }
  }
  return promise;
}

// Records what the run-time helpers of unit W1-RT do in the original. A case is data: this script
// runs it on Node, `sb-rt/tests/w1_replay.rs` runs the same data on the port, and the traces have
// to be equal line for line. SB_SEED draws the random cases again.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-rt/record-w1.ts rust/fixtures/sb-rt/w1.json
import fs from "node:fs";
import fsp from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { hostname, tmpdir } from "node:os";
import { join, posix, win32 } from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

// Faults in rename, as the other process of Windows would make them.
const renameFaults: string[] = [];
const renames: string[] = [];
const realRenameSync = fs.renameSync;
const realRename = fsp.rename;
let renameRoot = "";
const shownPath = (p: string) =>
  String(p)
    .split(renameRoot || "\0").join("$T")
    .replace(/\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".$TMP");
const fault = (from: string, to: string) => {
  if (renameRoot) renames.push(`rename ${shownPath(from)} -> ${shownPath(to)}`);
  const code = renameFaults.shift();
  if (code === undefined || code === "") return;
  throw Object.assign(new Error(`${code}: simulated`), { code });
};
fs.renameSync = ((from: string, to: string) => {
  fault(from, to);
  return realRenameSync(from, to);
}) as typeof fs.renameSync;
fsp.rename = (async (from: string, to: string) => {
  fault(from, to);
  return realRename(from, to);
}) as typeof fsp.rename;
syncBuiltinESMExports();

const { FakeClock, SystemClock } = await import("../../../src/agent-core/control/clock.js");
const { withProjectMutation } = await import("../../../src/agents/multi/project-mutation-queue.js");
const { SingleFlightCache } = await import("../../../src/channels/single-flight-cache.js");
const { startDeadline, whileAskingAPerson } = await import("../../../src/common/asking-a-person.js");
const atomic = await import("../../../src/common/atomic-file.js");
const { LRUCache } = await import("../../../src/common/lru-cache.js");
const { isAtOrInside, isStrictlyInside } = await import("../../../src/common/path-containment.js");
const { acquireProjectWriteLock, holderIsAlive } = await import("../../../src/common/project-write-lock.js");
const { resolveStradaHomeEntry } = await import("../../../src/common/strada-home-entry.js");
const { readProcessBootStart } = await import("../../../src/core/process-start-time.js");
const provenance = await import("../../../src/learning/run-provenance.js");
const { HnswWriteMutex } = await import("../../../src/memory/unified/hnsw-write-mutex.js");
const { AsyncLock } = await import("../../../src/vault/async-lock.js");
const { createLogger, getLogRingBuffer } = await import("../../../src/utils/logger.js");

/* eslint-disable @typescript-eslint/no-explicit-any */
type Step = any[];
const record = recorder("sb-rt/w1");
const linux = recorder("sb-rt/w1-linux");
const seed = Number(process.env.SB_SEED ?? 20261224);
let rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const many = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const realSetTimeout = globalThis.setTimeout;
const realSetImmediate = globalThis.setImmediate;
const immediate = () => new Promise<void>((done) => setImmediate(done));
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
const tick = async (n: number) => {
  for (let i = 0; i < n; i++) await null;
};
const busy = (ms: number) => {
  const from = Date.now();
  while (Date.now() - from < ms);
};
const drain = async () => {
  await sleep(60);
  for (let i = 0; i < 40; i++) await immediate();
};

let trace: string[] = [];
const say = (line: string) => trace.push(line);
/** A chain that says each tick it takes, to measure the distances between the others. */
const counter = async (n: number) => {
  for (let i = 0; i < n; i++) {
    await null;
    say(`tick ${i}`);
  }
};

// ---------------------------------------------------------------------------------------------
// setInterval.

async function runInterval(spec: any): Promise<string[]> {
  trace = [];
  const handles = new Map<string, any>();
  const step = (who: string, s: Step) => {
    const [op, a, b, c] = s;
    if (op === "log") say(`${who} ${a}`);
    else if (op === "interval") {
      let fired = 0;
      handles.set(a, setInterval(() => {
        fired += 1;
        say(`${a} fire ${fired}`);
        for (const inner of (c as Record<string, Step[]>)[String(fired)] ?? []) step(a, inner);
      }, b));
    } else if (op === "timeout") {
      handles.set(a, setTimeout(() => {
        say(`${a} timeout`);
        for (const inner of c ?? []) step(a, inner);
      }, b));
    } else if (op === "clear") clearInterval(handles.get(a));
    else if (op === "unref") handles.get(a).unref();
    else if (op === "micro") void (async () => {
      await null;
      say(`${who} micro`);
    })();
    else if (op === "immediate") setImmediate(() => say(`${who} immediate`));
    else if (op === "busy") busy(a);
  };
  for (const s of spec.steps) step("main", s);
  await sleep(spec.wait);
  for (const handle of handles.values()) clearInterval(handle);
  for (let i = 0; i < 4; i++) await immediate();
  return trace;
}

const stop = (name: string): Step[] => [["clear", name]];
const intervals: Record<string, any> = {
  "fires until cleared from inside": {
    steps: [["interval", "a", 10, { "3": stop("a") }], ["log", "armed"]], wait: 80,
  },
  "a timer of the same delay armed in the callback comes before the next fire": {
    steps: [["interval", "a", 20, { "1": [["timeout", "t", 20, []]], "2": stop("a") }]], wait: 90,
  },
  "two of one period keep their order": {
    steps: [["interval", "a", 15, { "3": stop("a") }], ["interval", "b", 15, { "3": stop("b") }]], wait: 100,
  },
  "a callback longer than the period": {
    steps: [["interval", "a", 10, { "1": [["immediate"], ["timeout", "t", 10, []], ["busy", 35], ["micro"]], "3": stop("a") }]],
    wait: 120,
  },
  "what a callback queues runs before the next timer": {
    steps: [
      ["interval", "a", 10, { "1": [["micro"], ["immediate"]], "2": [["micro"], ...stop("a")] }],
      ["interval", "b", 10, { "1": [["micro"]], "2": stop("b") }],
      ["busy", 25],
    ],
    wait: 80,
  },
  "cleared by another timer": {
    steps: [["interval", "a", 20, {}], ["timeout", "t", 50, [["clear", "a"]]]], wait: 100,
  },
  "cleared before it fires": { steps: [["interval", "a", 5, {}], ["clear", "a"]], wait: 30 },
  "cleared while due": {
    steps: [["timeout", "t", 10, [["clear", "a"]]], ["interval", "a", 10, {}], ["busy", 20]], wait: 40,
  },
  "a period below one is one": {
    steps: [["interval", "a", 0, { "3": stop("a") }], ["timeout", "t", 30, []]], wait: 60,
  },
  "the next fire counts from before the callback": {
    steps: [["interval", "a", 40, { "1": [["busy", 30]], "2": stop("a") }], ["timeout", "t", 95, []]], wait: 130,
  },
  "a cleared timer takes its empty list with it": {
    steps: [
      ["timeout", "t", 40, []], ["clear", "t"], ["busy", 10],
      ["timeout", "c", 35, []], ["timeout", "a", 40, []], ["busy", 60],
    ],
    wait: 60,
  },
  "a callback clears its own timer and leaves a new empty list": {
    steps: [
      ["timeout", "t", 40, [
        ["clear", "t"], ["timeout", "u", 40, []], ["unref", "u"], ["clear", "u"],
      ]],
      ["timeout", "z", 60, [["timeout", "c", 35, []], ["timeout", "a", 40, []], ["busy", 60]]],
    ],
    wait: 180,
  },
  "a cleared timer that was unref'd leaves its empty list in its place": {
    steps: [
      ["timeout", "t", 40, []], ["unref", "t"], ["clear", "t"], ["busy", 10],
      ["timeout", "c", 35, []], ["timeout", "a", 40, []], ["busy", 60],
    ],
    wait: 60,
  },
};
for (const [name, spec] of Object.entries(intervals)) {
  await record.caseAsync(`interval ${name}`, "interval", spec, () => runInterval(spec));
}

// ---------------------------------------------------------------------------------------------
// Promise.all.

async function runAll(spec: any): Promise<string[]> {
  trace = [];
  const promises = (spec.items as any[]).map((item, i) => {
    let resolveIt!: (v: number) => void;
    let rejectIt!: (e: Error) => void;
    const promise = new Promise<number>((done, fail) => {
      resolveIt = done;
      rejectIt = fail;
    });
    promise.catch(() => undefined);
    const settle = () => {
      say(`p${i} settles`);
      if (item.fail) rejectIt(new Error(`boom ${i}`));
      else resolveIt(i);
    };
    if (item.at === "now") settle();
    else void (async () => {
      if (item.at === "tick") await tick(item.n);
      else for (let k = 0; k < item.n; k++) await immediate();
      settle();
    })();
    return promise;
  });
  const all = Promise.all(promises);
  say("made");
  void counter(14);
  try {
    say(`all ok ${(await all).join(",")}`);
  } catch (error) {
    say(`all err ${(error as Error).message}`);
  }
  await drain();
  return trace;
}

const allItem = () => ({
  at: pick(["now", "tick", "tick", "immediate"]),
  n: int(6),
  fail: chance(0.2),
});
const allSpecs: any[] = [
  { items: [] },
  { items: [{ at: "now" }, { at: "now" }] },
  { items: [{ at: "tick", n: 3 }, { at: "now", fail: true }, { at: "now", fail: true }] },
  ...many(60, () => ({ items: many(1 + int(5), allItem) })),
];
for (const [i, spec] of allSpecs.entries()) {
  await record.caseAsync(`all ${i}`, "all", spec, () => runAll(spec));
}

// ---------------------------------------------------------------------------------------------
// The three FIFO locks.

async function runLocks(spec: any): Promise<string[]> {
  trace = [];
  const locks = (spec.locks as string[]).map((kind) => {
    if (kind === "async") {
      const lock = new AsyncLock();
      return (fn: () => Promise<string>) => lock.run(fn);
    }
    if (kind === "hnsw") {
      const lock = new HnswWriteMutex();
      return (fn: () => Promise<string>) => lock.withLock(fn);
    }
    const root = kind.slice("project ".length);
    return (fn: () => Promise<string>) => withProjectMutation(root, fn);
  });
  const work = async (name: string, body: Step[]): Promise<string> => {
    say(`${name} in`);
    for (const [op, a, b, c] of body) {
      if (op === "tick") await tick(a);
      else if (op === "immediate") await immediate();
      else if (op === "sleep") await sleep(a);
      else if (op === "throw") {
        say(`${name} throws`);
        throw new Error(a);
      } else if (op === "nested") await take(a, b, c);
      else if (op === "detach") void take(a, b, c);
      say(`${name} ${op}`);
    }
    say(`${name} out`);
    return name;
  };
  const take = async (name: string, lock: number, body: Step[]): Promise<void> => {
    say(`${name} call`);
    try {
      say(`${name} ok ${await locks[lock]!(() => work(name, body))}`);
    } catch (error) {
      say(`${name} err ${(error as Error).message}`);
    }
  };
  void counter(spec.ticks ?? 0);
  for (const actor of spec.actors as any[]) {
    void (async () => {
      await tick(actor.ticks ?? 0);
      for (let i = 0; i < (actor.immediates ?? 0); i++) await immediate();
      if (actor.ms) await sleep(actor.ms);
      await take(actor.name, actor.lock, actor.body);
    })();
  }
  await drain();
  return trace;
}

const kinds = ["async", "hnsw", "project /p"];
const lockSpecs: any[] = [];
for (const kind of kinds) {
  lockSpecs.push(
    { locks: [kind], ticks: 12, actors: [{ name: "a", lock: 0, body: [] }] },
    { locks: [kind], ticks: 20, actors: [{ name: "a", lock: 0, body: [["tick", 2]] }, { name: "b", lock: 0, body: [] }, { name: "c", lock: 0, body: [] }] },
    { locks: [kind], ticks: 20, actors: [{ name: "a", lock: 0, body: [["immediate"], ["throw", "boom"]] }, { name: "b", lock: 0, body: [] }] },
    { locks: [kind], actors: [{ name: "a", lock: 0, body: [["sleep", 20]] }, { name: "b", lock: 0, ms: 5, body: [] }] },
    { locks: [kind], ticks: 20, actors: [{ name: "a", lock: 0, body: [["nested", "inner", 0, []]] }, { name: "b", lock: 0, body: [] }] },
  );
}
lockSpecs.push(
  // Two locks nested: holding one is not holding the other.
  { locks: ["async", "async"], ticks: 20, actors: [{ name: "a", lock: 0, body: [["nested", "b", 1, [["nested", "c", 0, []]]]] }, { name: "d", lock: 1, body: [] }] },
  { locks: ["async", "async"], ticks: 20, actors: [{ name: "a", lock: 0, body: [["nested", "b", 1, []], ["nested", "c", 1, []]] }] },
  // Work detached by the holder keeps the holder's mark after it has let go.
  { locks: ["async"], ticks: 30, actors: [{ name: "a", lock: 0, body: [["detach", "b", 0, []], ["tick", 3]] }] },
  { locks: ["hnsw"], ticks: 30, actors: [{ name: "a", lock: 0, body: [["detach", "b", 0, []], ["tick", 3]] }] },
  // One root, however it is spelled; another root does not wait.
  {
    locks: ["project /p", "project /p/./x/..", "project /q"],
    actors: [{ name: "a", lock: 0, body: [["immediate"]] }, { name: "b", lock: 1, body: [] }, { name: "c", lock: 2, body: [] }],
  },
  {
    locks: ["project rel", "project /p"],
    ticks: 20,
    actors: [{ name: "a", lock: 0, body: [["nested", "b", 1, []]] }, { name: "c", lock: 1, immediates: 1, body: [] }],
  },
);
const lockBody = (kind: string, locks: number, depth: number): Step[] =>
  many(int(4), (i) => {
    const r = int(10);
    if (r < 3) return ["tick", int(4)];
    if (r < 5) return ["immediate"];
    if (r === 5) return ["throw", `no ${int(100)}`];
    if (r === 6 && depth === 0 && kind === "async") return ["nested", `n${int(1000)}-${i}`, int(locks), lockBody(kind, locks, 1)];
    if (r === 7 && depth === 0) return ["detach", `d${int(1000)}-${i}`, int(locks), lockBody(kind, locks, 1)];
    return ["tick", 1];
  });
for (let i = 0; i < 90; i++) {
  const kind = kinds[i % 3]!;
  const locks = 1 + int(2);
  lockSpecs.push({
    locks: many(locks, (k) => (kind === "project /p" ? pick(["project /p", "project /p/", `project /r${k}`]) : kind)),
    ticks: int(25),
    actors: many(2 + int(4), (k) => ({
      name: `a${k}`,
      lock: int(locks),
      ticks: int(5),
      immediates: chance(0.3) ? int(3) : 0,
      body: lockBody(kind, locks, 0),
    })),
  });
}
for (const [i, spec] of lockSpecs.entries()) {
  await record.caseAsync(`lock ${i}`, "locks", spec, () => runLocks(spec));
}

// ---------------------------------------------------------------------------------------------
// The single-flight cache.

async function runFlight(spec: any): Promise<string[]> {
  trace = [];
  let now = 0;
  const cache = new SingleFlightCache<string>(spec.ttl, () => {
    say(`now ${now}`);
    return now;
  });
  let produced = 0;
  const call = (name: string, how: any) => {
    say(`${name} call`);
    let result: Promise<string>;
    try {
      result = cache.run(() => {
        const n = ++produced;
        say(`${name} produce ${n}`);
        if (how.reenter) call(`${name}'`, how.reenter);
        if (how.outcome === "throw") throw new Error(`thrown ${n}`);
        return (async () => {
          for (let i = 0; i < how.ticks; i++) await null;
          for (let i = 0; i < (how.immediates ?? 0); i++) await immediate();
          say(`${name} produced ${n}`);
          if (how.outcome === "err") throw new Error(`failed ${n}`);
          return `v${n}`;
        })();
      });
    } catch (error) {
      say(`${name} threw ${(error as Error).message}`);
      return;
    }
    result.then(
      (value) => say(`${name} ok ${value}`),
      (error) => say(`${name} err ${(error as Error).message}`),
    );
  };
  for (const [op, a, b] of spec.events as Step[]) {
    if (op === "call") call(a, b);
    else if (op === "now") now = a;
    else if (op === "clear") cache.clear();
    else if (op === "tick") await tick(a);
    else if (op === "immediate") await immediate();
    else if (op === "count") void counter(a);
  }
  await drain();
  return trace;
}

const how = (depth = 0): any => ({
  ticks: int(4),
  immediates: chance(0.25) ? 1 : 0,
  outcome: pick(["ok", "ok", "ok", "err", "throw"]),
  ...(depth === 0 && chance(0.1) ? { reenter: how(1) } : {}),
});
const flightSpecs: any[] = [
  { ttl: 1000, events: [["count", 12], ["call", "a", { ticks: 0, outcome: "ok" }], ["call", "b", { ticks: 0, outcome: "ok" }]] },
  { ttl: 1000, events: [["count", 12], ["call", "a", { ticks: 2, outcome: "err" }], ["call", "b", { ticks: 0, outcome: "ok" }]] },
  { ttl: 10, events: [["call", "a", { ticks: 0, outcome: "ok" }], ["immediate"], ["count", 6], ["call", "b", { ticks: 0, outcome: "ok" }], ["now", 9], ["call", "c", { ticks: 0, outcome: "ok" }], ["now", 10], ["call", "d", { ticks: 0, outcome: "ok" }]] },
  { ttl: 0, events: [["call", "a", { ticks: 0, outcome: "ok" }], ["immediate"], ["call", "b", { ticks: 0, outcome: "ok" }]] },
  ...many(80, () => ({
    ttl: pick([0, 1, 10, 1000]),
    events: many(3 + int(8), (i): Step => {
      const r = int(10);
      if (r < 5) return ["call", `c${i}`, how()];
      if (r === 5) return ["now", int(30)];
      if (r === 6) return ["clear"];
      if (r === 7) return ["immediate"];
      if (r === 8) return ["count", 1 + int(8)];
      return ["tick", int(6)];
    }),
  })),
];
for (const [i, spec] of flightSpecs.entries()) {
  await record.caseAsync(`flight ${i}`, "flight", spec, () => runFlight(spec));
}

// ---------------------------------------------------------------------------------------------
// Deadlines that stand still while a person is asked. Virtual time on both sides.

/**
 * Time that moves only when told to, with Node's order of timers: one list a delay, the list
 * that expires first (then the older one) runs all that is due in it, microtasks in between.
 */
async function withFakeTime<T>(run: (clock: { tickAsync(ms: number): Promise<void> }) => Promise<T>): Promise<T> {
  const RealDate = Date;
  const real = { setTimeout, clearTimeout, setInterval, clearInterval };
  let now = RealDate.now();
  let lists = 0;
  type Timer = { after: number; armed: number; cb: () => void; repeat: boolean; dead: boolean; unref(): void };
  const byDelay = new Map<number, { id: number; expiry: number; items: Timer[] }>();
  const insert = (timer: Timer, armed: number) => {
    timer.armed = armed;
    let list = byDelay.get(timer.after);
    if (!list) byDelay.set(timer.after, (list = { id: ++lists, expiry: armed + timer.after, items: [] }));
    list.items.push(timer);
  };
  const arm = (cb: () => void, ms: number, repeat: boolean) => {
    const after = ms >= 1 && ms <= 2147483647 ? Math.trunc(ms) : 1;
    const timer: Timer = { after, armed: 0, cb, repeat, dead: false, unref: () => undefined };
    insert(timer, now);
    return timer;
  };
  const sweep = (after: number) => {
    if (byDelay.get(after)?.items.length === 0) byDelay.delete(after);
  };
  const disarm = (timer: Timer | undefined) => {
    if (!timer) return;
    timer.dead = true;
    const list = byDelay.get(timer.after);
    if (!list) return;
    list.items = list.items.filter((t) => t !== timer);
    sweep(timer.after);
  };
  class FakeDate extends RealDate {
    constructor(...args: any[]) {
      super(...((args.length ? args : [now]) as [number]));
    }
    static override now() {
      return now;
    }
  }
  globalThis.Date = FakeDate as DateConstructor;
  globalThis.setTimeout = ((cb: () => void, ms: number) => arm(cb, ms, false)) as never;
  globalThis.setInterval = ((cb: () => void, ms: number) => arm(cb, ms, true)) as never;
  globalThis.clearTimeout = disarm as never;
  globalThis.clearInterval = disarm as never;
  const flush = () => new Promise<void>((done) => realSetImmediate(done));
  try {
    return await run({
      async tickAsync(ms: number) {
        const target = now + ms;
        await flush();
        for (;;) {
          let next: { id: number; expiry: number; items: Timer[] } | undefined;
          for (const list of byDelay.values()) {
            if (!next || list.expiry < next.expiry || (list.expiry === next.expiry && list.id < next.id)) next = list;
          }
          if (!next || next.expiry > target) break;
          now = Math.max(now, next.expiry);
          const head = next.items[0]!;
          if (now - head.armed < head.after) {
            next.id = ++lists;
            next.expiry = Math.max(head.armed + head.after, now + 1);
            continue;
          }
          next.items.shift();
          const started = now;
          head.cb();
          if (head.repeat && !head.dead) insert(head, started);
          sweep(head.after);
          await flush();
        }
        now = target;
        await flush();
      },
    });
  } finally {
    globalThis.Date = RealDate;
    Object.assign(globalThis, real);
  }
}

async function runDeadline(spec: any): Promise<string[]> {
  return withFakeTime(async (clock) => {
    trace = [];
    const from = Date.now();
    const at = () => Date.now() - from;
    const deadlines = new Map<string, ReturnType<typeof startDeadline>>();
    const body = async (steps: Step[]): Promise<void> => {
      for (const [op, a, b, c] of steps) {
        if (op === "sleep") await sleep(a);
        else if (op === "deadline") {
          const deadline = startDeadline(b, () => say(`${a} expired at ${at()}`));
          deadlines.set(a, deadline);
          await deadline.run(() => body(c));
        } else if (op === "arm") {
          deadlines.set(a, startDeadline(b, () => say(`${a} expired at ${at()}`)));
        } else if (op === "ask") {
          say(`ask at ${at()}`);
          try {
            await whileAskingAPerson(() => body(a));
          } catch (error) {
            say(`ask failed ${(error as Error).message}`);
          }
          say(`answered at ${at()}`);
        } else if (op === "clear") deadlines.get(a)?.clear();
        else if (op === "par") await Promise.all((a as Step[][]).map(body));
        else if (op === "detach") void body(a).catch((error) => say(`detached failed ${error.message} at ${at()}`));
        else if (op === "throw") throw new Error(a);
      }
    };
    void body(spec.steps).then(() => say(`done at ${at()}`), (error) => say(`failed ${error.message} at ${at()}`));
    await clock.tickAsync(20000);
    return trace;
  });
}

let deadlineNames = 0;
const asking = (depth: number): Step[] =>
  many(1 + int(3), (): Step => {
    const r = int(depth > 2 ? 2 : 9);
    if (r === 0) return ["sleep", 1 + int(400)];
    if (r === 1) return ["sleep", 1 + int(90)];
    if (r === 2 || r === 3) return ["deadline", `d${deadlineNames++}`, int(500), asking(depth + 1)];
    if (r === 4 || r === 5) return ["ask", asking(depth + 1)];
    if (r === 6) return ["par", many(2, () => asking(depth + 1))];
    if (r === 7) return ["clear", `d${int(deadlineNames + 1)}`];
    return chance(0.3) ? ["throw", "gone"] : ["detach", asking(depth + 1)];
  });
const deadlineSpecs: any[] = [
  { steps: [["deadline", "d", 100, [["sleep", 40], ["par", [[["ask", [["sleep", 500]]]], [["ask", [["sleep", 900]]]]]], ["sleep", 200]]]] },
  { steps: [["deadline", "o", 100, [["deadline", "i", 50, [["ask", [["clear", "i"], ["sleep", 400]]]]]]]] },
  { steps: [["arm", "a", 30], ["ask", [["sleep", 100]]]] },
  { steps: [["deadline", "d", 50, [["sleep", 80], ["ask", [["sleep", 100]]], ["sleep", 10]]]] },
  { steps: [["deadline", "d", 0, [["ask", [["sleep", 100]]]]]] },
  { steps: [["deadline", "d", -5, [["sleep", 7]]]] },
  { steps: [["deadline", "d", 100, [["sleep", 100], ["ask", [["sleep", 10]]]]]] },
  { steps: [["deadline", "d", 60, [["detach", [["sleep", 30], ["ask", [["sleep", 100]]]]]]], ["sleep", 40], ["ask", [["sleep", 500]]]] },
  { steps: [["deadline", "d", 60, [["ask", [["sleep", 20], ["throw", "gone"]]], ["sleep", 100]]]] },
  ...many(80, () => ({ steps: [["deadline", `d${deadlineNames++}`, 50 + int(600), asking(1)], ...asking(1)] })),
];
for (const [i, spec] of deadlineSpecs.entries()) {
  await record.caseAsync(`deadline ${i}`, "deadline", spec, () => runDeadline(spec));
}

// ---------------------------------------------------------------------------------------------
// Clocks.

const num = (v: any): number => (v === "NaN" ? NaN : v === "inf" ? Infinity : v);
const show = (n: number) => String(n);
function runFakeClock(spec: any): string[] {
  trace = [];
  const clock = new FakeClock(spec.start === undefined ? undefined : num(spec.start));
  const handles: { id: number }[] = [];
  const step = ([op, a, b]: Step) => {
    if (op === "set") {
      const index = handles.length;
      handles.push({ id: -1 });
      const handle = clock.setTimer(num(a), () => {
        say(`fire ${index} at ${show(clock.now())}`);
        for (const inner of b ?? []) step(inner);
      });
      handles[index] = handle;
      say(`set ${index} id ${handle.id}`);
    } else if (op === "clear") {
      if (handles[a]) clock.clearTimer(handles[a]!);
    } else if (op === "advance") {
      clock.advance(num(a));
      say(`advanced to ${show(clock.now())}`);
    } else if (op === "now") say(`now ${show(clock.now())}`);
    else say(`pending ${clock.pendingTimers()}`);
  };
  for (const s of spec.steps as Step[]) step(s);
  say(`end ${show(clock.now())} ${clock.pendingTimers()}`);
  return trace;
}
const delay = () => pick([0, 1, 2, 5, 10, 10, -3, 2.5, "NaN", "inf"]);
const clockStep = (depth: number): Step => {
  const r = int(10);
  if (r < 4) return ["set", delay(), depth < 2 && chance(0.4) ? many(1 + int(3), () => clockStep(depth + 1)) : []];
  if (r === 4) return ["clear", int(8)];
  if (r < 7 && depth === 0) return ["advance", delay()];
  if (r === 7) return ["now"];
  return ["pending"];
};
const clockSpecs: any[] = [
  { steps: [["set", 10], ["set", 5], ["set", 5], ["advance", 4], ["advance", 100], ["pending"]] },
  { start: 100, steps: [["set", 5, [["set", 0], ["set", 5], ["set", 100]]], ["advance", 10]] },
  { start: "NaN", steps: [["set", 1], ["advance", 10]] },
  { steps: [["set", 1], ["advance", "NaN"], ["set", 1], ["advance", 10], ["advance", "inf"]] },
  ...many(80, () => ({ ...(chance(0.3) ? { start: int(1000) } : {}), steps: many(3 + int(10), () => clockStep(0)) })),
];
for (const [i, spec] of clockSpecs.entries()) {
  record.case(`fake clock ${i}`, "fake-clock", spec, () => runFakeClock(spec));
}

async function runSystemClock(spec: any): Promise<string[]> {
  trace = [];
  const clock = new SystemClock();
  const handles: { id: number }[] = [];
  const step = ([op, a, b]: Step) => {
    if (op === "set") {
      const index = handles.length;
      handles.push({ id: -1 });
      handles[index] = clock.setTimer(num(a), () => {
        say(`fire ${index}`);
        for (const inner of b ?? []) step(inner);
      });
      say(`set ${index} id ${handles[index]!.id}`);
    } else if (op === "clear") {
      if (handles[a]) clock.clearTimer(handles[a]!);
    } else if (op === "busy") busy(a);
  };
  for (const s of spec.steps as Step[]) step(s);
  await sleep(150);
  return trace;
}
const systemSpecs: any[] = [
  { steps: [["set", 40], ["set", 10], ["set", -5], ["set", "NaN"], ["busy", 20]] },
  { steps: [["set", 10, [["clear", 0], ["clear", 1], ["set", 0]]], ["set", 30], ["clear", 9]] },
  { steps: [["set", 10, [["set", 10], ["clear", 1]]], ["set", 10], ["set", 40], ["clear", 2], ["clear", 2]] },
];
for (const [i, spec] of systemSpecs.entries()) {
  await record.caseAsync(`system clock ${i}`, "system-clock", spec, () => runSystemClock(spec));
}

// ---------------------------------------------------------------------------------------------
// The LRU cache.

function runLru(spec: any): string[] {
  trace = [];
  const cache = new LRUCache<string, number>(num(spec.max));
  for (const [op, a, b] of spec.steps as Step[]) {
    if (op === "set") cache.set(a, b);
    else if (op === "get") say(`get ${a} ${cache.get(a)}`);
    else if (op === "delete") say(`delete ${a} ${cache.delete(a)}`);
    else if (op === "clear") cache.clear();
    say(`${cache.size} [${[...cache.values()].join(",")}] ${JSON.stringify([...cache.entries()])}`);
  }
  return trace;
}
const key = () => pick(["a", "b", "c", "d", "e"]);
const lruSpecs: any[] = many(60, () => ({
  max: pick([0, 1, 2, 3, 4, 2.5, -1, "NaN", "inf"]),
  steps: many(4 + int(20), (i): Step => {
    const r = int(10);
    if (r < 5) return ["set", key(), i];
    if (r < 8) return ["get", key()];
    if (r === 8) return ["delete", key()];
    return chance(0.3) ? ["clear"] : ["get", key()];
  }),
}));
for (const [i, spec] of lruSpecs.entries()) record.case(`lru ${i}`, "lru", spec, () => runLru(spec));

// ---------------------------------------------------------------------------------------------
// Path containment, by both rules.

const pathCase = (name: string, style: "posix" | "win32", root: string, candidate: string) => {
  const rules = style === "posix" ? posix : win32;
  record.case(name, "contain", { style, root, candidate }, () => [
    rules.relative(root, candidate),
    rules.isAbsolute(candidate),
    isAtOrInside(root, candidate, rules),
    isStrictlyInside(root, candidate, rules),
  ]);
};
// Relative paths are resolved against the folder the process stands in.
const stoodIn = process.cwd();
process.chdir("/");
const posixPart = () => pick(["p", "P", "a", "..", ".", "", "..cache", "pp", "p-old", " ", "é", "İ"]);
const posixPath = () => `${chance(0.8) ? "/" : ""}${many(int(5), posixPart).join("/")}${chance(0.15) ? "/" : ""}`;
const winPart = () => pick(["p", "P", "Proj", "proj", "a", "..", ".", "", "..cache", "C:", "c:", "D:", "?", "UNC", "server", "share", "İ", "ß", "a b"]);
const winPath = () =>
  pick(["", "\\", "/", "C:\\", "c:/", "D:\\", "C:", "\\\\server\\share\\", "//Server/share", "\\\\?\\C:\\", "\\\\.\\", "\\\\?\\UNC\\s\\h\\", "\\\\"]) +
  many(int(5), winPart).join(pick(["\\", "/", "\\"])) +
  (chance(0.15) ? "\\" : "");
for (let i = 0; i < 250; i++) {
  const root = posixPath();
  pathCase(`posix ${i}`, "posix", root, chance(0.5) ? `${root}/${posixPath()}` : posixPath());
}
for (let i = 0; i < 500; i++) {
  const root = winPath();
  pathCase(`win32 ${i}`, "win32", root, chance(0.5) ? `${root}\\${many(int(3), winPart).join("\\")}` : winPath());
}

process.chdir(stoodIn);

// ---------------------------------------------------------------------------------------------
// Run provenance.

function runProvenanceCase(spec: any): string[] {
  trace = [];
  const body = (steps: Step[]) => {
    for (const [op, a, b] of steps) {
      if (op === "with") provenance.withRunProvenance(a, () => body(b));
      else if (op === "current") say(JSON.stringify(provenance.runProvenance()));
      else if (op === "tags") say(JSON.stringify(provenance.provenanceTags(a)));
      else if (op === "tagsOf") say(JSON.stringify(provenance.provenanceTags(a, b ?? undefined)));
      else if (op === "tagsNone") say(JSON.stringify(provenance.provenanceTags(a, null)));
      else if (op === "task") say(JSON.stringify(provenance.taskProvenance(a)));
    }
  };
  body(spec.steps);
  return trace;
}
const some = <T>(k: string, v: T) => (chance(0.5) ? { [k]: v } : {});
const campaign = () => pick(["", "campaign_9", "c", "İ😀"]);
const prov = () => (chance(0.2) ? null : { ...some("runId", `task_${int(9)}`), ...some("campaignId", campaign()), ...some("unattended", chance(0.5)) });
const tagList = () => many(int(4), () => pick(["chain", "campaign:c", "campaign:campaign_9", "x", "campaign:"]));
const provStep = (depth: number): Step => {
  const r = int(8);
  if (r < 2 && depth < 3) return ["with", prov(), many(1 + int(4), () => provStep(depth + 1))];
  if (r === 2) return ["tags", tagList()];
  if (r === 3) return ["tagsOf", tagList(), prov()];
  if (r === 4) return ["tagsNone", tagList()];
  if (r === 5) return ["task", { id: `t${int(9)}`, ...some("campaignId", campaign()), ...some("agentId", pick(["", "ag"])), ...some("origin", pick(["daemon", "user", ""])) }];
  return ["current"];
};
for (let i = 0; i < 60; i++) {
  const spec = { steps: many(2 + int(6), () => provStep(0)) };
  record.case(`provenance ${i}`, "provenance", spec, () => runProvenanceCase(spec));
}

// ---------------------------------------------------------------------------------------------
// Atomic files.

const stamps = [0, 1, -1, 1758795072345, 253402300800000, -62198755200001, 8.64e15, "NaN", 8.64e15 + 1];
for (const [i, ms] of [...stamps, ...many(20, () => int(4e12) - 1e12)].entries()) {
  record.case(`corrupt path ${i}`, "corrupt-path", { path: "/x/memory.json", ms }, () =>
    atomic.corruptFilePath("/x/memory.json", new Date(num(ms))));
}

/** setTimeout and Atomics.wait that say how long they were asked to wait, and do not. */
async function noting<T>(run: () => Promise<T>): Promise<T> {
  const wait = Atomics.wait;
  globalThis.setTimeout = ((fn: () => void, ms: number) => {
    say(`sleep ${ms}`);
    return realSetTimeout(fn, 0);
  }) as typeof setTimeout;
  Atomics.wait = ((_a: any, _b: any, _c: any, ms: number) => {
    say(`sleepSync ${ms}`);
    return "timed-out";
  }) as typeof Atomics.wait;
  try {
    return await run();
  } finally {
    globalThis.setTimeout = realSetTimeout;
    Atomics.wait = wait;
  }
}

function listing(root: string): string {
  const out: string[] = [];
  const walk = (dir: string) => {
    for (const name of fs.readdirSync(dir).sort()) {
      const full = join(dir, name);
      const stat = fs.lstatSync(full);
      const shown = full.slice(root.length + 1).replace(/\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".$TMP")
        .replace(/corrupt-\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z/g, "corrupt-$ISO");
      if (stat.isDirectory()) {
        out.push(`${shown}/`);
        walk(full);
      } else out.push(`${shown} ${(stat.mode & 0o777).toString(8)} ${JSON.stringify(fs.readFileSync(full, "latin1"))}`);
    }
  };
  walk(root);
  return out.join("; ");
}

async function runAtomic(spec: any): Promise<string[]> {
  trace = [];
  const root = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "sb-atomic-")));
  renameRoot = root;
  const shownError = (e: unknown) => {
    const { code, message } = e as NodeJS.ErrnoException;
    return `${code} ${shownPath(message)}`;
  };
  try {
    for (const [op, a, b, c] of spec.steps as Step[]) {
      renames.length = 0;
      renameFaults.length = 0;
      if (op === "file") fs.writeFileSync(join(root, a), b, { mode: 0o644 });
      else if (op === "dir") fs.mkdirSync(join(root, a), { recursive: true });
      else if (op === "list") say(listing(root));
      else {
        const faults: string[] = (op === "move" || op === "moveSync" ? b : c) ?? [];
        renameFaults.push(...faults);
        const mode = spec.mode === undefined ? {} : { mode: spec.mode };
        await noting(async () => {
          try {
            if (op === "write") await atomic.writeFileAtomic(join(root, a), b, mode);
            else if (op === "writeSync") atomic.writeFileAtomicSync(join(root, a), b, mode);
            else {
              const moved = op === "move"
                ? await atomic.moveAsideCorruptFile(join(root, a))
                : atomic.moveAsideCorruptFileSync(join(root, a));
              say(`moved ${moved === null ? null : shownPath(moved).replace(/\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z/, "$ISO")}`);
              return;
            }
            say("written");
          } catch (error) {
            say(`error ${shownError(error)}`);
          }
        });
        for (const line of renames) say(line.replace(/\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z/, "$ISO"));
        say(`${renameFaults.length} faults left`);
      }
    }
    return trace;
  } finally {
    renameRoot = "";
    renameFaults.length = 0;
    fs.rmSync(root, { recursive: true, force: true });
  }
}
const codes = () => pick(["EPERM", "EACCES", "EBUSY", "EBUSY", "EXDEV", "ENOSPC", ""]);
const faults = () => (chance(0.6) ? many(int(9), () => (chance(0.8) ? pick(["EPERM", "EACCES", "EBUSY"]) : codes())) : []);
const target = () => pick(["data", "data", "other", "sub/inner", "missing/inner", "adir", "data/below"]);
const atomicSpecs: any[] = [
  { steps: [["file", "data", "old"], ["write", "data", "new"], ["list"]] },
  { steps: [["writeSync", "data", "é\u0000😀", ["EBUSY"]], ["list"]] },
  { steps: [["file", "data", "old"], ["write", "data", "new", ["EPERM", "EPERM", "EPERM", "EPERM", "EPERM", "EPERM"]], ["list"]] },
  { steps: [["file", "data", "old"], ["writeSync", "data", "new", ["EPERM", "EPERM", "EPERM", "EPERM", "EPERM", "EPERM"]], ["list"]] },
  { steps: [["file", "data", "old"], ["write", "data", "new", ["EPERM", "EBUSY", "EACCES"]], ["list"]] },
  { mode: 0o600, steps: [["write", "data", "x"], ["writeSync", "other", "y"], ["list"]] },
  { steps: [["move", "missing"], ["moveSync", "missing"], ["file", "data", "{trunc"], ["move", "data", ["EBUSY"]], ["list"]] },
  ...many(60, () => ({
    steps: [
      ["file", "data", "old"],
      ["dir", "adir"],
      ["dir", "sub"],
      ...many(1 + int(3), (): Step => {
        const op = pick(["write", "writeSync", "move", "moveSync"]);
        return op.startsWith("write") ? [op, target(), `payload ${int(100)}`, faults()] : [op, target(), faults()];
      }),
      ["list"],
    ],
  })),
  { steps: [["write", "nul\0", "x"], ["writeSync", "nul\0", "x"], ["move", "nul\0"], ["moveSync", "nul\0"], ["list"]] },
];
for (const [i, spec] of atomicSpecs.entries()) {
  await record.caseAsync(`atomic ${i}`, "atomic", spec, () => runAtomic(spec));
}

// ---------------------------------------------------------------------------------------------
// The logger of the two lock cases and of the app home.

const logFile = join(tmpdir(), "w1.log");
createLogger("debug", logFile);
/** The ring keeps a fixed number of entries: read it often and count from its end. */
let lastEntry: unknown = null;
const newLogs = () => {
  const all = getLogRingBuffer();
  const from = lastEntry === null ? 0 : all.lastIndexOf(lastEntry as never) + 1;
  if (all.length) lastEntry = all[all.length - 1];
  return all.slice(from);
};

// ---------------------------------------------------------------------------------------------
// The app home.

function runHome(spec: any): string[] {
  trace = [];
  const root = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "sb-home-")));
  const home = join(root, "home");
  fs.mkdirSync(home);
  // Written back key by key: the real environment is what `homedir` reads.
  const keys = ["HOME", "STRADA_LAUNCH_CWD", "STRADA_HOME"];
  const before = keys.map((key) => [key, process.env[key]] as const);
  const clean = (s: string) => s.split(root).join("$T");
  const real = (s: string) => s.split("$T").join(root);
  try {
    process.env.HOME = home;
    process.env.STRADA_LAUNCH_CWD = root;
    if (spec.env === undefined) delete process.env.STRADA_HOME;
    else process.env.STRADA_HOME = real(spec.env);
    newLogs();
    for (const [op, a] of spec.steps as Step[]) {
      if (op === "dir") fs.mkdirSync(join(root, a), { recursive: true });
      else if (op === "file") fs.writeFileSync(join(root, a), "{}");
      else {
        say(clean(resolveStradaHomeEntry(...(a as string[]))));
        for (const entry of newLogs()) say(clean(JSON.stringify([entry.level, entry.message, entry.meta])));
      }
    }
    return trace;
  } finally {
    for (const [key, value] of before) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    fs.rmSync(root, { recursive: true, force: true });
  }
}
let homeCase = 0;
const homeSpec = () => {
  // The notice is said once a path: every case has segments of its own.
  const own = `e${homeCase++}`;
  const seg = () => pick([[own], [own, "b"], [own, "b", "c"], [`${own}.json`], [own, "..", `${own}x`], [".", own], []]);
  const entries = [own, `${own}/b`, `${own}x`, `${own}.json`];
  return {
    env: pick([undefined, "$T/app", "$T/app", "", "   ", " $T/app ", "rel/app", "$T/home/.strada", "$T/home/.strada/", "$T/file"]),
    steps: [
      ["file", "file"],
      ...many(int(3), (): Step => {
        const at = `${pick(["home/.strada", "home/.strada", "app"])}/${pick(entries)}`;
        return ["dir", chance(0.8) ? at : at.split("/").slice(0, -1).join("/")];
      }),
      ...(chance(0.2) ? [["dir", "home/.strada"], ["file", `home/.strada/${own}`]].slice(0, 1) : []),
      ...many(1 + int(3), (): Step => ["entry", seg()]),
      ["dir", `app/${own}`],
      ["entry", [own]],
    ],
  };
};
const homeSpecs = [
  { env: "$T/app", steps: [["dir", "home/.strada/skills"], ["entry", ["skills"]], ["entry", ["skills"]], ["dir", "app/skills"], ["entry", ["skills"]]] },
  { env: "$T/app", steps: [["dir", "home/.strada"], ["file", "home/.strada/f"], ["entry", ["f", "below"]], ["entry", ["f"]]] },
  ...many(60, homeSpec),
];
for (const [i, spec] of homeSpecs.entries()) {
  record.case(`home ${i}`, "home", spec, () => runHome(spec));
}

// ---------------------------------------------------------------------------------------------
// The project write lock. Virtual time; what is the machine's own is written over.

async function runLock(spec: any): Promise<string[]> {
  return withFakeTime(async (clock) => {
    trace = [];
    const root = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "sb-pwl-")));
    const locks = join(root, ".strada", "locks");
    const dir = join(locks, "project-write.lock");
    const from = Date.now();
    const ids: string[] = [];
    const id = (s: string) => {
      if (!ids.includes(s)) ids.push(s);
      return `$ID${ids.indexOf(s)}`;
    };
    const clean = (s: string) =>
      s.split(root).join("$T")
        .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, id)
        .split(JSON.stringify(hostname())).join('"$HOST"')
        .split(`"pid":${process.pid}`).join('"pid":"$SELF"')
        .split(`"pid":${process.ppid}`).join('"pid":"$PARENT"')
        .replace(/"at":"(\d{4}-[^"]*)"/g, (all, at) => (at.startsWith("2026-01-01") ? all : `"at":"+${Date.parse(at) - from}"`))
        .replace(/"started":"[0-9a-f-]{36}:\d+"/g, '"started":"$STARTED"')
        .replace(/"started":"\$ID\d+:\d+"/g, '"started":"$STARTED"');
    const real = (s: string) =>
      s.split('"$HOST"').join(JSON.stringify(hostname()))
        .split('"$SELF"').join(String(process.pid))
        .split('"$PARENT"').join(String(process.ppid));
    const logs = () => {
      for (const entry of newLogs()) say(`log ${clean(JSON.stringify([entry.level, entry.message, entry.meta]))}`);
    };
    const snapshot = () => {
      const walk = (at: string): string[] => {
        if (!fs.existsSync(at) || !fs.statSync(at).isDirectory()) return [];
        return fs.readdirSync(at).sort().flatMap((name) => {
          const full = join(at, name);
          if (fs.statSync(full).isDirectory()) return [`${name}/`, ...walk(full).map((n) => `${name}/${n}`)];
          return [`${name} ${clean(fs.readFileSync(full, "utf8"))}`];
        });
      };
      say(`files ${walk(locks).join(" | ")}`);
    };
    const age = (path: string, ms: number) => {
      const when = new Date(Date.now() - ms);
      fs.utimesSync(path, when, when);
    };
    const held = new Map<string, any>();
    renameRoot = root;
    newLogs();
    try {
      for (const [op, a, b] of spec.steps as Step[]) {
        renames.length = 0;
        if (op === "lockdir") {
          fs.mkdirSync(dir, { recursive: true });
          if (a !== null) fs.writeFileSync(join(dir, "owner"), real(a));
          // Always an age: a file just written is as old as the clock's grain.
          if (a !== null) age(join(dir, "owner"), b ?? 10);
          age(dir, b ?? 10);
        } else if (op === "marker") {
          fs.mkdirSync(`${dir}.reclaiming`, { recursive: true });
          if (a !== undefined) age(`${dir}.reclaiming`, a);
        } else if (op === "unmarker") fs.rmSync(`${dir}.reclaiming`, { recursive: true, force: true });
        else if (op === "grave") {
          fs.mkdirSync(`${dir}.reclaimed`, { recursive: true });
          fs.writeFileSync(join(`${dir}.reclaimed`, "owner"), "old");
        } else if (op === "file") {
          fs.mkdirSync(join(root, ".strada"), { recursive: true });
          fs.writeFileSync(join(root, a), "");
        } else if (op === "fault") renameFaults.push(...(a as string[]));
        else if (op === "acquire") {
          void acquireProjectWriteLock(root, b).then((handle) => {
            held.set(a, handle);
            say(`${a} acquired ${handle.acquired} at ${Date.now() - from}`);
          });
          await clock.tickAsync(0);
        } else if (op === "release") held.get(a)?.release();
        else if (op === "advance") await clock.tickAsync(a);
        else if (op === "snapshot") snapshot();
        for (const line of renames) say(line);
        logs();
      }
      snapshot();
      // Whatever is still held is let go, so that no timer of this case outlives it.
      renameFaults.length = 0;
      fs.rmSync(`${dir}.reclaiming`, { recursive: true, force: true });
      await clock.tickAsync(200_000);
      for (const handle of held.values()) handle.release();
      await clock.tickAsync(1000);
      newLogs();
      return trace;
    } finally {
      renameRoot = "";
      renameFaults.length = 0;
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
}

const GONE = 2 ** 30;
const owner = (fields: object) => JSON.stringify({ pid: GONE, host: "$HOST", token: "dead", at: "2026-01-01T00:00:00.000Z", ...fields });
const owners = () =>
  pick([
    null,
    owner({}),
    owner({ host: "elsewhere" }),
    owner({ pid: "$SELF" }),
    owner({ pid: "$SELF", incarnation: "an-earlier-process" }),
    owner({ pid: "$SELF", incarnation: 7 }),
    owner({ pid: "$PARENT" }),
    owner({ pid: "12" }),
    owner({ pid: 1.5 }),
    owner({ pid: -(2 ** 40) }),
    owner({ pid: 1e300 }),
    owner({ token: 5 }),
    "[]",
    "null",
    "3",
    "not json",
    "",
    '{"token":"only"}',
  ]);
const options = () => ({
  timeoutMs: pick([0, 1, 100, 300, 600, 1001]),
  ...(chance(0.7) ? { staleMs: pick([0, 1, 5000, 600_000]) } : {}),
});
const lockStep = (): Step => {
  const r = int(14);
  if (r < 3) return ["acquire", `h${int(3)}`, options()];
  if (r < 5) return ["release", `h${int(3)}`];
  if (r < 8) return ["advance", pick([1, 251, 501, 1001, 30_001, 61_001])];
  if (r === 8) return ["lockdir", owners(), ...(chance(0.6) ? [pick([0, 10_000, 3_600_000])] : [])];
  if (r === 9) return ["marker", ...(chance(0.5) ? [pick([0, 10_000, 3_600_000])] : [])];
  if (r === 10) return ["unmarker"];
  if (r === 11) return ["fault", many(1 + int(2), () => pick(["EPERM", "EBUSY", "ENOENT", "EACCES", ""]))];
  if (r === 12) return ["grave"];
  return ["snapshot"];
};
const quick = { timeoutMs: 100 };
const lockSpecsW: any[] = [
  { steps: [["acquire", "a", quick], ["snapshot"], ["release", "a"], ["release", "a"], ["snapshot"]] },
  { steps: [["lockdir", owner({})], ["acquire", "a", { timeoutMs: 2000 }], ["advance", 251], ["snapshot"], ["release", "a"]] },
  { steps: [["lockdir", owner({ pid: "$SELF" })], ["acquire", "a", { timeoutMs: 300, staleMs: 1 }], ["advance", 501]] },
  { steps: [["acquire", "a", quick], ["lockdir", owner({ pid: "$SELF", token: "somebody-else" })], ["release", "a"], ["snapshot"]] },
  { steps: [["lockdir", null], ["acquire", "a", { timeoutMs: 200, staleMs: 600_000 }], ["advance", 251], ["acquire", "b", { timeoutMs: 10_000, staleMs: 0 }], ["advance", 251]] },
  { steps: [["acquire", "a", quick], ["marker"], ["release", "a"], ["snapshot"], ["unmarker"], ["advance", 1001], ["snapshot"]] },
  { steps: [["acquire", "a", quick], ["fault", ["EPERM"]], ["release", "a"], ["snapshot"], ["advance", 1001], ["snapshot"]] },
  { steps: [["acquire", "a", quick], ["marker"], ["release", "a"], ["advance", 61_001], ["snapshot"]] },
  { steps: [["acquire", "a", quick], ["advance", 30_001], ["snapshot"], ["advance", 30_001], ["snapshot"], ["release", "a"], ["advance", 30_001], ["snapshot"]] },
  { steps: [["acquire", "a", quick], ["marker", 0], ["release", "a"], ["release", "a"], ["advance", 120_002], ["snapshot"]] },
  { steps: [["lockdir", owner({})], ["marker"], ["acquire", "a", { timeoutMs: 300 }], ["advance", 501], ["unmarker"], ["acquire", "b", { timeoutMs: 2000 }], ["advance", 251]] },
  { steps: [["lockdir", owner({})], ["marker", 3_600_000], ["grave"], ["acquire", "a", { timeoutMs: 0 }], ["snapshot"]] },
  { steps: [["lockdir", owner({ host: "elsewhere" }), 3_600_000], ["acquire", "a", { timeoutMs: 100, staleMs: 5000 }], ["snapshot"]] },
  { steps: [["lockdir", owner({})], ["fault", ["ENOENT"]], ["acquire", "a", { timeoutMs: 0 }], ["snapshot"], ["advance", 251]] },
  { steps: [["file", ".strada/locks"], ["acquire", "a", { timeoutMs: 300 }], ["advance", 501], ["snapshot"]] },
  { steps: [["acquire", "a", quick], ["acquire", "b", { timeoutMs: 1001 }], ["advance", 501], ["release", "a"], ["advance", 251], ["release", "b"]] },
  ...many(140, () => ({ steps: many(4 + int(10), lockStep) })),
];
for (const [i, spec] of lockSpecsW.entries()) {
  await linux.caseAsync(`project lock ${i}`, "project-lock", spec, () => runLock(spec));
}

// holderIsAlive, asked directly.
const aliveOwners: any[] = [
  null,
  { pid: "$SELF", host: "some-other-host", token: "t", at: "" },
  { pid: "$SELF", host: "$HOST", token: "t", at: "" },
  { pid: "$PARENT", host: "$HOST", token: "t", at: "" },
  { pid: "$PARENT", host: "$HOST", token: "t", at: "", started: "no:1" },
  { pid: "$PARENT", host: "$HOST", token: "t", at: "", started: 1 },
  { pid: "$SELF", host: "$HOST", token: "t", at: "", started: "no:1" },
  { pid: "$SELF", host: "$HOST", token: "t", incarnation: "x" },
  { pid: 2 ** 30, host: "$HOST", token: "t" },
  { pid: 1, host: "$HOST", token: "t" },
  { pid: 1, host: "$HOST", token: "t", started: "no:1" },
  { pid: 0, host: "$HOST" },
  { pid: -1, host: "$HOST" },
  { pid: 2 ** 32 + 1, host: "$HOST" },
  { pid: null, host: "$HOST" },
  { host: "$HOST" },
];
for (const [i, value] of aliveOwners.entries()) {
  linux.case(`holder ${i}`, "holder", { owner: value }, () => {
    const real = value && {
      ...value,
      ...(value.pid === "$SELF" ? { pid: process.pid } : value.pid === "$PARENT" ? { pid: process.ppid } : {}),
      ...(value.host === "$HOST" ? { host: hostname() } : {}),
    };
    const alive = holderIsAlive(real);
    return alive === undefined ? "unknown" : alive;
  });
}

// ---------------------------------------------------------------------------------------------
// The boot-relative start of a process, from a /proc made for the case.

function runBootStart(spec: any): unknown {
  const root = fs.mkdtempSync(join(tmpdir(), "sb-proc-"));
  try {
    fs.mkdirSync(join(root, "sys", "kernel", "random"), { recursive: true });
    if (spec.boot !== null) fs.writeFileSync(join(root, "sys", "kernel", "random", "boot_id"), spec.boot);
    fs.mkdirSync(join(root, "42"));
    if (spec.stat !== null) fs.writeFileSync(join(root, "42", "stat"), spec.stat);
    return readProcessBootStart(42, root);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
const ticks = () => pick(["987654", "0", "", " ", "1e3", "0x1f", "12abc", "-5", "1.50", "Infinity", "000123", "9007199254740993", "\n77\n"]);
for (let i = 0; i < 60; i++) {
  const fields = many(pick([19, 19, 19, 5, 30]), (k) => String(k + 3));
  if (fields.length > 19) fields[19] = ticks();
  else if (chance(0.7)) fields.push(ticks());
  const spec = {
    boot: pick(["6f1c-0001\n", "6f1c-0001\n", "  b  ", "", " \n", "é\ufeff", null]),
    stat: chance(0.05) ? null : pick([`42 (node (x) y) ${fields.join(" ")}\n`, `42 (n) ${fields.join(" ")}`, fields.join(" "), "", ")", "42 (😀) )é " + fields.join(" ")]),
  };
  linux.case(`boot start ${i}`, "boot-start", spec, () => runBootStart(spec));
}

record.write();
linux.write(process.env.SB_REPLAY_OUT!.replace(/\.json$/, ".linux.json"));

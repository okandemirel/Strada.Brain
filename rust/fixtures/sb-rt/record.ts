// Records the orders the kernel has to keep. A case is a small program in data: this script runs
// it on Node (with the original `CancelToken` and `TypedEventBus`), and `tests/replay.rs` runs
// the same data on `sb-rt`. What comes back is the trace of what happened, in order.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-rt/record.ts rust/fixtures/sb-rt/order.json
import { EventEmitter } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createCancelToken, type CancelToken } from "../../../src/agent-core/control/cancel-token.js";
import {
  describeCancelReason,
  isBenign,
  type CancelReason,
} from "../../../src/agent-core/control/cancel-reason.js";
import { TypedEventBus } from "../../../src/core/event-bus.js";
import { createLogger } from "../../../src/utils/logger.js";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */
type Step = any[];

const record = recorder("sb-rt/order");
let rand = random(Number(process.env.SB_SEED ?? 20261223));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;

const immediate = () => new Promise<void>((resolve) => setImmediate(resolve));
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Where an exception thrown by a signal listener goes, and a failure nobody awaits. */
let trace: string[] = [];
process.on("uncaughtException", (error) => {
  trace.push(`uncaught ${(error as Error).message}`);
});
process.on("unhandledRejection", (error) => {
  trace.push(`unhandled ${(error as Error).message}`);
});
/** Synchronous work that takes this long. */
const busy = (ms: number) => {
  const from = Date.now();
  while (Date.now() - from < ms);
};
/** What `sb_rt::abortable` is for: the wait ends with the signal, the work goes on. */
const abortable = <T>(promise: Promise<T>, signal: AbortSignal) =>
  new Promise<T>((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const onAbort = () => reject(signal.reason);
    signal.addEventListener("abort", onAbort, { once: true });
    void promise.then((value) => {
      signal.removeEventListener("abort", onAbort);
      resolve(value);
    });
  });
/** Lets everything the program started run out, timers of a few milliseconds included. */
async function drain() {
  await sleep(40);
  for (let i = 0; i < 20; i++) await immediate();
}

// ---------------------------------------------------------------------------------------------
// Cancel tokens and abort signals.

const why = (reason: unknown): string => {
  if (reason === undefined || reason === null) return "-";
  const value = reason as { kind?: string; name?: string; message?: string };
  if (value.kind !== undefined) return describeCancelReason(reason as CancelReason);
  return value.name ?? String(reason);
};

async function runCancel(steps: Step[]): Promise<string[]> {
  trace = [];
  const out = trace;
  const tokens = new Map<string, CancelToken>();
  const controllers = new Map<string, AbortController>();
  const signals = new Map<string, AbortSignal>();
  const undo = new Map<string, () => void>();

  const state = (name: string) => {
    const token = tokens.get(name);
    if (token) {
      return `${name}=${why(token.reason)},${token.aborted},${why(token.signal.reason)},${token.isBenign()}`;
    }
    const signal = signals.get(name)!;
    return `${name}=${signal.aborted},${why(signal.reason)}`;
  };
  const everyState = () => [...tokens.keys(), ...signals.keys()].map(state).join(" ");
  const signalOf = (name: string) => tokens.get(name)?.signal ?? signals.get(name);

  const run = (actions: Step[]) => {
    for (const action of actions) step(action);
  };
  const callback = (label: string, body: Step) => (reason?: unknown) => {
    out.push(`fire ${label} ${why(reason)} | ${everyState()}`);
    run(body[0]);
    if (body[1]) throw new Error(`${label} threw`);
  };

  function step([op, ...args]: Step): void {
    if (op === "new") tokens.set(args[0], createCancelToken());
    else if (op === "child") {
      const parent = tokens.get(args[0]);
      if (parent) tokens.set(args[1], parent.child());
    } else if (op === "cancel") tokens.get(args[0])?.cancel(args[1]);
    else if (op === "detach") tokens.get(args[0])?.detach();
    else if (op === "register" || op === "onAbort") {
      const [owner, label, body] = args;
      const token = tokens.get(owner);
      if (!token) return;
      try {
        if (op === "register") {
          const registration = token.registerInFlight(label, callback(label, body));
          undo.set(label, () => registration.dispose());
        } else {
          undo.set(label, token.onAbort(callback(label, body)));
        }
      } catch (error) {
        out.push(`threw ${(error as Error).message}`);
      }
    } else if (op === "listen") {
      const [owner, label, body] = args;
      const signal = signalOf(owner);
      if (!signal) return;
      const fire = callback(label, body);
      const listener = () => fire(signal.reason);
      signal.addEventListener("abort", listener, { once: true });
      undo.set(label, () => signal.removeEventListener("abort", listener));
    } else if (op === "undo") undo.get(args[0])?.();
    else if (op === "controller") {
      const controller = new AbortController();
      controllers.set(args[0], controller);
      signals.set(args[0], controller.signal);
    } else if (op === "any") {
      const from = (args[1] as string[]).map(signalOf).filter((s): s is AbortSignal => !!s);
      signals.set(args[0], AbortSignal.any(from));
    } else if (op === "abort") {
      const controller = controllers.get(args[0]);
      if (args.length > 1) controller?.abort(args[1]);
      else controller?.abort();
    } else if (op === "timeout") {
      // What JSON cannot hold is written as a string.
      const delay = typeof args[1] === "string" ? Number(args[1]) : args[1];
      try {
        signals.set(args[0], AbortSignal.timeout(delay));
      } catch (error) {
        out.push(`threw ${(error as Error).name} ${(error as Error).message}`);
      }
    }
    else if (op === "forget") signals.delete(args[0]);
    else if (op === "state") out.push(`state ${everyState()}`);
    else throw new Error(`no such step: ${op}`);
  }

  run(steps);
  out.push("returned");
  await drain();
  out.push(`end ${everyState()}`);
  return out;
}

// ---------------------------------------------------------------------------------------------
// Async functions, promises, timers, races.

interface Program {
  tasks: Record<string, Step[]>;
  main: Step[];
}

async function runAsync(program: Program): Promise<string[]> {
  trace = [];
  const out = trace;
  const promises = new Map<string, Promise<unknown>>();
  const resolvers = new Map<string, () => void>();
  const controllers = new Map<string, AbortController>();
  const races = new Map<string, Promise<string>>();
  const controller = (name: string) => {
    if (!controllers.has(name)) controllers.set(name, new AbortController());
    return controllers.get(name)!;
  };
  const named = (names: string[]) =>
    names.filter((n) => promises.has(n)).map((n) => promises.get(n)!.then(() => n));

  /** The steps that do not wait. True if `step` was one of them. */
  function now(who: string, [op, ...args]: Step): boolean {
    if (op === "log") out.push(`${who} ${args[0]}`);
    else if (op === "defer") {
      promises.set(args[0], new Promise<void>((resolve) => resolvers.set(args[0], resolve)));
    } else if (op === "resolve") resolvers.get(args[0])?.();
    else if (op === "start") promises.set(args[1], body(args[0]));
    else if (op === "detach") void body(args[0]);
    else if (op === "timer") {
      const [ms, label, steps] = args;
      setTimeout(() => {
        out.push(`${label} fired`);
        for (const s of steps as Step[]) now(label, s);
      }, ms);
    } else if (op === "immediateDo") {
      const [label, steps] = args;
      setImmediate(() => {
        out.push(`${label} ran`);
        for (const s of steps as Step[]) now(label, s);
      });
    } else if (op === "busy") busy(args[0]);
    else if (op === "abort") controller(args[0]).abort();
    else if (op === "fail") {
      void (async () => {
        throw new Error(args[0]);
      })();
    } else if (op === "boom") {
      const made = new AbortController();
      made.signal.addEventListener("abort", () => {
        throw new Error(`${args[0]} threw`);
      });
      made.abort();
    } else if (op === "outside") {
      // Settled by a callback of its own, as a library settles one.
      const resolve = resolvers.get(args[0]);
      setImmediate(() => resolve?.());
    } else if (op === "raceNow") races.set(args[0], Promise.race(named(args[1])));
    else return false;
    return true;
  }

  async function body(name: string): Promise<void> {
    for (const s of program.tasks[name]!) await wait(name, s);
    out.push(`${name} done`);
  }

  async function wait(who: string, step: Step): Promise<void> {
    if (now(who, step)) return;
    const [op, ...args] = step;
    if (op === "await") {
      const promise = promises.get(args[0]);
      if (!promise) return;
      await promise;
      out.push(`${who} got ${args[0]}`);
    } else if (op === "call" || op === "inline") {
      await body(args[0]);
      out.push(`${who} back from ${args[0]}`);
    } else if (op === "yield") {
      await Promise.resolve();
      out.push(`${who} yielded`);
    } else if (op === "immediate") {
      await immediate();
      out.push(`${who} immediate`);
    } else if (op === "sleep") {
      await sleep(args[0]);
      out.push(`${who} slept ${args[0]}`);
    } else if (op === "race") {
      const names = (args[0] as string[]).filter((n) => promises.has(n));
      if (names.length === 0) return;
      const won = await Promise.race(names.map((n) => promises.get(n)!.then(() => n)));
      out.push(`${who} raced ${won}`);
    } else if (op === "awaitRace") {
      const won = await races.get(args[0]);
      out.push(`${who} raced ${won}`);
    } else if (op === "abortable") {
      const promise = promises.get(args[0]);
      if (!promise) return;
      try {
        await abortable(promise, controller(args[1]).signal);
        out.push(`${who} got ${args[0]}`);
      } catch {
        out.push(`${who} gave up on ${args[0]}`);
      }
    } else if (op === "giveUpThen") {
      // In one function: what the given-up wait leaves behind meets the next wait here.
      const [first, signal, next] = args;
      try {
        await abortable(promises.get(first)!, controller(signal).signal);
      } catch {
        out.push(`${who} gave up on ${first}`);
      }
      if (next === null) await immediate();
      else await promises.get(next);
      out.push(`${who} went on`);
    } else throw new Error(`no such step: ${op}`);
  }

  // Not awaited: a program may wait for something that never comes, and the case ends there.
  void (async () => {
    for (const step of program.main) await wait("main", step);
    out.push("main done");
  })();
  await drain();
  return out;
}

// ---------------------------------------------------------------------------------------------
// Node's EventEmitter.

async function runEmitter(steps: Step[]): Promise<string[]> {
  trace = [];
  const out = trace;
  const emitter = new EventEmitter();
  emitter.setMaxListeners(0);
  const listeners = new Map<string, [string, (value: number) => void]>();

  function step([op, ...args]: Step): void {
    if (op === "on" || op === "once") {
      const [event, label, actions] = args;
      const listener = (value: number) => {
        out.push(`${label} got ${event} ${value}`);
        for (const action of actions as Step[]) step(action);
      };
      listeners.set(label, [event, listener]);
      if (op === "on") emitter.on(event, listener);
      else emitter.once(event, listener);
    } else if (op === "off") {
      const found = listeners.get(args[0]);
      if (found) emitter.off(found[0], found[1]);
    } else if (op === "emit") {
      const had = emitter.emit(args[0], args[1]);
      out.push(`emitted ${args[0]} ${args[1]} ${had}`);
    } else if (op === "count") {
      out.push(`count ${args[0]} ${emitter.listenerCount(args[0])}`);
    } else if (op === "throw") throw new Error(args[0]);
    else throw new Error(`no such step: ${op}`);
  }

  for (const s of steps) {
    try {
      step(s);
    } catch (error) {
      out.push(`caught ${(error as Error).message}`);
    }
  }
  return out;
}

// ---------------------------------------------------------------------------------------------
// The typed bus of core/event-bus.ts.

async function runBus(steps: Step[]): Promise<string[]> {
  trace = [];
  const out = trace;
  const bus = new TypedEventBus<Record<string, number>>();
  // The report goes through the logger a tick later; here it is noted where it is made.
  (bus as any).logError = (event: string, error: Error) => {
    out.push(`error ${event} ${error.message}`);
  };
  const listeners = new Map<string, [string, (value: number) => void]>();
  const resolvers = new Map<string, () => void>();
  const promises = new Map<string, Promise<void>>();

  function step([op, ...args]: Step): void {
    if (op === "defer") {
      promises.set(args[0], new Promise<void>((resolve) => resolvers.set(args[0], resolve)));
    } else if (op === "resolve") resolvers.get(args[0])?.();
    else if (op === "on") {
      const [event, label, actions, waits, throws] = args;
      const sync = (value: number) => {
        out.push(`${label} got ${event} ${value}`);
        for (const action of actions as Step[]) step(action);
        if (throws) throw new Error(`${label} threw`);
      };
      const later = async (value: number) => {
        out.push(`${label} got ${event} ${value}`);
        for (const action of actions as Step[]) step(action);
        await promises.get(waits);
        out.push(`${label} finished`);
        if (throws) throw new Error(`${label} rejected`);
      };
      const listener = waits === null ? sync : later;
      listeners.set(label, [event, listener]);
      bus.on(event, listener);
    } else if (op === "off") {
      const found = listeners.get(args[0]);
      if (found) bus.off(found[0], found[1]);
    } else if (op === "again") {
      const found = listeners.get(args[0]);
      if (found) bus.on(found[0], found[1]);
    } else if (op === "emit") {
      bus.emit(args[0], args[1]);
      out.push(`emitted ${args[0]} ${args[1]}`);
    } else if (op === "count") {
      out.push(`count ${args[0]} ${bus.listenerCount(args[0])}`);
    } else if (op === "shutdown") {
      void bus.shutdown().then(() => out.push("shut down"));
      out.push("shutting down");
    } else throw new Error(`no such step: ${op}`);
  }

  for (const s of steps) {
    step(s);
    await immediate();
  }
  await drain();
  return out;
}

// ---------------------------------------------------------------------------------------------
// The cases.

const cancel = (name: string, steps: Step[]) =>
  record.caseAsync(name, "cancel", steps, () => runCancel(steps));
const program = (name: string, value: Program) =>
  record.caseAsync(name, "async", value, () => runAsync(value));
const emitter = (name: string, steps: Step[]) =>
  record.caseAsync(name, "emitter", steps, () => runEmitter(steps));
const bus = (name: string, steps: Step[]) =>
  record.caseAsync(name, "bus", steps, () => runBus(steps));

const user = { kind: "user-cancel" };
const stall = { kind: "provider-stall", scope: "call" };
const reasons: CancelReason[] = [
  { kind: "user-cancel" },
  { kind: "task-winddown" },
  { kind: "first-success-satisfied" },
  { kind: "provider-stall", scope: "call" },
  { kind: "provider-stall", scope: "task" },
  { kind: "hard-timeout", scope: "call" },
  { kind: "hard-timeout", scope: "task" },
  { kind: "task-inactivity" },
  { kind: "budget-exhausted", resource: "tokens" },
  { kind: "budget-exhausted", resource: "cost" },
  { kind: "verdict-stop", cause: "health" },
  { kind: "verdict-stop", cause: "loop-detected" },
];
for (const [i, reason] of [
  ...reasons,
  ...reasons.map((rootCause) => ({ kind: "parent-cancelled" as const, rootCause })),
  {
    kind: "parent-cancelled" as const,
    rootCause: { kind: "parent-cancelled" as const, rootCause: reasons[0]! },
  },
].entries()) {
  record.case(`reason ${i}`, "reason", reason, () => [describeCancelReason(reason), isBenign(reason)]);
}

const none: Step = [[], false];
const boom: Step = [[], true];

await cancel("fan-out order: in flight, children, signal, listeners", [
  ["new", "root"],
  ["onAbort", "root", "listener", none],
  ["listen", "root", "on-signal", none],
  ["child", "root", "kid"],
  ["register", "root", "fetch", none],
  ["register", "kid", "kid-fetch", none],
  ["onAbort", "kid", "kid-listener", none],
  ["register", "root", "spawn", none],
  ["cancel", "root", user],
  ["state"],
]);
await cancel("the first reason wins, also from inside a callback", [
  ["new", "root"],
  ["register", "root", "fetch", [[["cancel", "root", stall]], false]],
  ["cancel", "root", user],
  ["cancel", "root", stall],
  ["state"],
]);
await cancel("a throwing callback stops nothing", [
  ["new", "root"],
  ["register", "root", "a", boom],
  ["register", "root", "b", none],
  ["child", "root", "kid"],
  ["register", "kid", "kid-a", boom],
  ["listen", "root", "s1", boom],
  ["listen", "root", "s2", none],
  ["onAbort", "root", "l1", boom],
  ["onAbort", "root", "l2", none],
  ["cancel", "root", user],
]);
await cancel("a callback removes later ones", [
  ["new", "root"],
  ["register", "root", "a", [[["undo", "b"], ["undo", "l1"], ["undo", "s2"]], false]],
  ["register", "root", "b", none],
  ["listen", "root", "s1", [[["undo", "s3"], ["undo", "l2"]], false]],
  ["listen", "root", "s2", none],
  ["listen", "root", "s3", none],
  ["onAbort", "root", "l1", none],
  ["onAbort", "root", "l2", none],
  ["onAbort", "root", "l3", none],
  ["cancel", "root", user],
]);
await cancel("a callback detaches a child not yet reached", [
  ["new", "root"],
  ["child", "root", "first"],
  ["child", "root", "second"],
  ["register", "first", "a", [[["detach", "second"]], false]],
  ["register", "second", "b", none],
  ["cancel", "root", user],
  ["state"],
]);
await cancel("work added during the fan-out is aborted at once", [
  ["new", "root"],
  [
    "register",
    "root",
    "a",
    [
      [
        ["child", "root", "late"],
        ["register", "root", "late-fetch", none],
        ["onAbort", "root", "late-listener", none],
        ["listen", "root", "late-signal", none],
      ],
      false,
    ],
  ],
  ["listen", "root", "s1", [[["listen", "root", "too-late", none]], false]],
  ["cancel", "root", user],
  ["state"],
]);
await cancel("registering on a cancelled token runs and throws to the caller", [
  ["new", "root"],
  ["cancel", "root", user],
  ["register", "root", "a", boom],
  ["onAbort", "root", "b", boom],
  ["listen", "root", "s", none],
  ["child", "root", "kid"],
  ["child", "kid", "grandkid"],
  ["state"],
]);
await cancel("depth first through grandchildren", [
  ["new", "root"],
  ["child", "root", "a"],
  ["child", "root", "b"],
  ["child", "a", "a1"],
  ["register", "a1", "deep", none],
  ["register", "b", "shallow", none],
  ["onAbort", "a", "a-listener", none],
  ["cancel", "root", { kind: "task-winddown" }],
  ["state"],
]);
await cancel("a child cancels alone and leaves its parent", [
  ["new", "root"],
  ["child", "root", "a"],
  ["register", "a", "once", none],
  ["cancel", "a", stall],
  ["cancel", "root", user],
  ["state"],
]);
await cancel("disposing twice and after the fact", [
  ["new", "root"],
  ["register", "root", "a", none],
  ["onAbort", "root", "b", none],
  ["undo", "a"],
  ["undo", "a"],
  ["register", "root", "c", none],
  ["cancel", "root", user],
  ["undo", "c"],
  ["undo", "b"],
  ["state"],
]);
await cancel("abort without a reason, twice", [
  ["controller", "c"],
  ["listen", "c", "one", none],
  ["listen", "c", "two", none],
  ["abort", "c"],
  ["abort", "c", user],
  ["state"],
]);
await cancel("any: flags are set before the source listeners run", [
  ["controller", "a"],
  ["controller", "b"],
  ["listen", "a", "a-before", none],
  ["any", "both", ["a", "b"]],
  ["any", "nested", ["both"]],
  ["listen", "nested", "nested-1", none],
  ["listen", "both", "both-1", none],
  ["listen", "a", "a-after", none],
  ["abort", "a", stall],
  ["abort", "b", user],
  ["state"],
]);
await cancel("any of an aborted signal is aborted at once", [
  ["controller", "a"],
  ["controller", "b"],
  ["abort", "b", stall],
  ["abort", "a", user],
  ["any", "both", ["a", "b"]],
  ["listen", "both", "never", none],
  ["state"],
]);
await cancel("any over a token signal", [
  ["new", "root"],
  ["controller", "call"],
  ["any", "both", ["call", "root"]],
  ["listen", "both", "fetch", none],
  ["onAbort", "root", "listener", none],
  ["cancel", "root", user],
  ["state"],
]);
await cancel("a timeout signal", [
  ["timeout", "t", 5],
  ["controller", "c"],
  ["any", "both", ["t", "c"]],
  ["listen", "both", "fired", none],
  ["state"],
]);

await cancel("a listened-to any signal nobody holds still fires", [
  ["controller", "a"],
  ["any", "both", ["a"]],
  ["listen", "both", "kept", none],
  ["forget", "both"],
  ["abort", "a", user],
  ["state"],
]);
await cancel("a listener added during dispatch runs unless the last one added it", [
  ["controller", "a"],
  ["listen", "a", "one", [[["listen", "a", "added-by-one", none]], false]],
  ["listen", "a", "two", [[["listen", "a", "added-by-two", [[["listen", "a", "added-by-last", none]], false]]], false]],
  ["abort", "a", user],
  ["controller", "b"],
  ["listen", "b", "only", [[["listen", "b", "never", none]], false]],
  ["abort", "b", user],
]);
await cancel("a listener removes the next one and adds another", [
  ["controller", "a"],
  ["listen", "a", "one", [[["undo", "two"], ["listen", "a", "late", none]], false]],
  ["listen", "a", "two", none],
  ["listen", "a", "three", none],
  ["abort", "a", user],
  ["controller", "b"],
  ["listen", "b", "first", [[["undo", "second"], ["listen", "b", "late-b", none]], false]],
  ["listen", "b", "second", none],
  ["abort", "b", user],
]);

// Random trees: every name may be used before it exists, which both sides skip.
for (let i = 0; i < 250; i++) {
  const names = ["root", "a", "b", "c"];
  const signalNames = [...names, "x", "y", "z"];
  let labels = 0;
  const made: string[] = [];
  const action = (depth: number): Step => {
    const kind = int(depth > 2 ? 5 : 9);
    if (kind === 0) return ["cancel", pick(names), pick(reasons)];
    if (kind === 1) return ["detach", pick(names)];
    if (kind === 2) return ["undo", made.length ? pick(made) : "none"];
    if (kind === 3) return ["child", pick(names), pick(names.slice(1))];
    if (kind === 4) return ["abort", pick(["x", "y"]), pick(reasons)];
    const label = `${["register", "onAbort", "listen", "register"][kind - 5]}${labels++}`;
    made.push(label);
    const body = [int(3) === 0 ? [action(depth + 1)] : [], int(5) === 0];
    const op = ["register", "onAbort", "listen", "register"][kind - 5]!;
    return [op, pick(op === "listen" ? signalNames : names), label, body];
  };
  const steps: Step[] = [["new", "root"], ["controller", "x"], ["controller", "y"], ["child", "root", "a"]];
  for (let j = 4 + int(14); j > 0; j--) {
    steps.push(int(8) === 0 ? ["any", "z", [pick(signalNames), pick(signalNames)]] : action(0));
  }
  steps.push(["state"], ["cancel", "root", pick(reasons)], ["state"]);
  await cancel(`random tree ${i}`, steps);
}

const tasks = (value: Record<string, Step[]>, main: Step[]): Program => ({ tasks: value, main });

await program(
  "an async function runs to its first await before the caller goes on",
  tasks({ a: [["log", "begins"], ["yield"], ["log", "ends"]] }, [
    ["start", "a", "pa"],
    ["log", "after the call"],
    ["await", "pa"],
  ]),
);
await program(
  "tasks resume in the order their promises were resolved, not started",
  tasks({ a: [["await", "x"]], b: [["await", "y"]] }, [
    ["defer", "x"],
    ["defer", "y"],
    ["start", "a", "pa"],
    ["start", "b", "pb"],
    ["resolve", "y"],
    ["resolve", "x"],
    ["log", "resolved both"],
  ]),
);
await program(
  "waiters of one promise resume in the order they awaited",
  tasks({ a: [["await", "x"]], b: [["await", "x"]], c: [["await", "x"]] }, [
    ["defer", "x"],
    ["start", "c", "pc"],
    ["start", "a", "pa"],
    ["start", "b", "pb"],
    ["resolve", "x"],
  ]),
);
await program(
  "await of a settled promise still takes a tick",
  tasks({ a: [["await", "x"]], b: [["yield"], ["yield"]] }, [
    ["defer", "x"],
    ["resolve", "x"],
    ["start", "b", "pb"],
    ["start", "a", "pa"],
    ["log", "main goes on"],
  ]),
);
await program(
  "await of a call takes the tick the call takes",
  tasks({ inner: [["log", "in"]], a: [["call", "inner"], ["log", "after"]], b: [["yield"], ["yield"]] }, [
    ["start", "a", "pa"],
    ["start", "b", "pb"],
  ]),
);
await program(
  "an inlined await skips the tick",
  tasks(
    {
      inner: [["await", "x"]],
      a: [["inline", "inner"], ["log", "after"]],
      b: [["await", "y"], ["yield"], ["log", "b second"]],
    },
    [["defer", "x"], ["defer", "y"], ["start", "a", "pa"], ["start", "b", "pb"], ["resolve", "x"], ["resolve", "y"]],
  ),
);
await program(
  "race: the first in the list among the settled",
  tasks({ a: [["log", "a"]], b: [["log", "b"]], r: [["race", ["pb", "pa"]]] }, [
    ["start", "a", "pa"],
    ["start", "b", "pb"],
    ["start", "r", "pr"],
  ]),
);
await program(
  "race: the first to settle among the pending, two ticks after",
  tasks(
    {
      a: [["await", "x"]],
      b: [["await", "y"]],
      r: [["race", ["pa", "pb"]]],
      direct: [["await", "pb"]],
      late: [["await", "pb"], ["yield"], ["log", "late two"]],
    },
    [
      ["defer", "x"],
      ["defer", "y"],
      ["start", "a", "pa"],
      ["start", "b", "pb"],
      ["start", "r", "pr"],
      ["start", "direct", "pd"],
      ["start", "late", "pl"],
      ["resolve", "y"],
      ["resolve", "x"],
    ],
  ),
);
await program(
  "microtasks run before the next macrotask",
  tasks(
    {
      a: [["immediate"], ["yield"], ["yield"], ["log", "a last"]],
      b: [["immediate"], ["log", "b"]],
      c: [["yield"], ["yield"], ["yield"], ["log", "c"]],
    },
    [["start", "a", "pa"], ["start", "b", "pb"], ["start", "c", "pc"], ["log", "started"]],
  ),
);
await program(
  "timers of one delay fire in the order they were set, each with its microtasks",
  tasks(
    {
      a: [["sleep", 5], ["yield"], ["yield"], ["log", "a last"]],
      b: [["sleep", 5], ["log", "b"]],
      c: [["sleep", 1], ["log", "c"]],
      d: [["sleep", 0], ["log", "d"]],
    },
    [["start", "a", "pa"], ["start", "b", "pb"], ["start", "c", "pc"], ["start", "d", "pd"]],
  ),
);
await program(
  "a timer callback runs a whole start before its microtasks",
  tasks({ a: [["yield"], ["log", "a"]], b: [["log", "b"]] }, [
    ["timer", 5, "t1", [["start", "a", "pa"], ["log", "sync"], ["start", "b", "pb"]]],
    ["timer", 5, "t2", [["log", "second timer"]]],
  ]),
);
await program(
  "a detached call runs beside its caller",
  tasks({ a: [["yield"], ["log", "a"]], b: [["detach", "a"], ["log", "b goes on"], ["yield"], ["log", "b"]] }, [
    ["start", "b", "pb"],
  ]),
);

// Random programs over the same steps.
for (let i = 0; i < 500; i++) {
  const count = 2 + int(5);
  const defers = ["x", "y", "z"];
  const names = Array.from({ length: count }, (_, j) => `t${j}`);
  const handles = [...names.map((n) => `p${n}`), ...defers];
  const step = (at: number): Step => {
    const kind = int(11);
    if (kind <= 2) return ["await", pick(handles)];
    if (kind === 3) return ["yield"];
    if (kind === 4) return int(2) ? ["immediate"] : ["yield"];
    if (kind === 5) return ["resolve", pick(defers)];
    if (kind === 6 && at + 1 < count) return ["call", `t${at + 1 + int(count - at - 1)}`];
    if (kind === 7) return ["race", [pick(handles), pick(handles), pick(handles)].slice(0, 1 + int(3))];
    if (kind === 8 && at + 1 < count) {
      const callee = `t${at + 1 + int(count - at - 1)}`;
      return ["start", callee, `p${callee}`];
    }
    return ["log", `s${int(100)}`];
  };
  const body: Record<string, Step[]> = {};
  names.forEach((name, at) => {
    body[name] = Array.from({ length: 1 + int(5) }, () => step(at));
  });
  const main: Step[] = defers.map((d) => ["defer", d]);
  for (const name of names) {
    if (int(4) !== 0) main.push(["start", name, `p${name}`]);
    if (int(3) === 0) main.push(["resolve", pick(defers)]);
  }
  for (let j = 1 + int(5); j > 0; j--) {
    main.push(pick<Step>([["resolve", pick(defers)], ["await", pick(handles)], ["yield"], ["immediate"]]));
  }
  for (const d of defers) main.push(["resolve", d]);
  await program(`random program ${i}`, tasks(body, main));
}

await emitter("listeners run in order, on the stack", [
  ["on", "a", "one", []],
  ["on", "a", "two", [["emit", "b", 2]]],
  ["on", "a", "three", []],
  ["on", "b", "other", []],
  ["emit", "a", 1],
  ["emit", "none", 3],
]);
await emitter("the first throw ends the emit and reaches the caller", [
  ["on", "a", "one", []],
  ["on", "a", "two", [["throw", "two failed"]]],
  ["on", "a", "three", []],
  ["on", "b", "outer", [["emit", "a", 5], ["emit", "c", 6]]],
  ["emit", "a", 1],
  ["emit", "b", 2],
]);
await emitter("once, off and on during an emit", [
  ["once", "a", "once", [["emit", "a", 2]]],
  ["on", "a", "adds", [["on", "a", "added", []], ["off", "last"]]],
  ["on", "a", "last", []],
  ["emit", "a", 1],
  ["count", "a"],
  ["emit", "a", 3],
]);
for (let i = 0; i < 100; i++) {
  let labels = 0;
  let value = 0;
  const make = (depth: number): Step => {
    const kind = int(depth > 1 ? 4 : 6);
    if (kind === 0) return ["off", `l${int(labels + 1)}`];
    if (kind === 1 && depth > 0) return ["throw", `failure ${value++}`];
    if (kind === 2) return depth > 1 ? ["count", "a"] : ["emit", pick(["a", "b"]), value++];
    if (kind === 3) return ["count", pick(["a", "b"])];
    const op = pick(["on", "once"]);
    const event = pick(["a", "b"]);
    const label = `l${labels++}`;
    return [op, event, label, int(2) ? [make(depth + 1)] : []];
  };
  // An emit inside a listener of the same event would never end: only `once` may do it.
  const steps: Step[] = [];
  for (let j = 3 + int(8); j > 0; j--) steps.push(make(0));
  steps.push(["emit", "a", 100], ["emit", "b", 101]);
  const loops = JSON.stringify(steps).includes('"on"') && /"on","[ab]","l\d+",\[\["emit"/.test(JSON.stringify(steps));
  if (!loops) await emitter(`random emitter ${i}`, steps);
}

await bus("a failing listener is reported and the rest run", [
  ["on", "a", "one", [], null, false],
  ["on", "a", "two", [], null, true],
  ["on", "a", "three", [], null, false],
  ["emit", "a", 1],
  ["count", "a"],
]);
await bus("shutdown waits for the listeners still running and drops later emits", [
  ["defer", "x"],
  ["defer", "y"],
  ["on", "a", "slow", [], "x", false],
  ["on", "a", "fails", [], "y", true],
  ["on", "a", "quick", [], null, false],
  ["emit", "a", 1],
  ["shutdown"],
  ["emit", "a", 2],
  ["count", "a"],
  ["resolve", "y"],
  ["resolve", "x"],
  ["emit", "a", 3],
]);
await bus("an async listener runs to its first await inside emit", [
  ["defer", "x"],
  ["on", "a", "first", [["emit", "b", 2]], "x", false],
  ["on", "b", "nested", [], null, false],
  ["on", "a", "second", [], null, false],
  ["emit", "a", 1],
  ["resolve", "x"],
  ["shutdown"],
]);
await bus("the same listener subscribed twice is one subscription", [
  ["on", "a", "one", [], null, false],
  ["again", "one"],
  ["emit", "a", 1],
  ["count", "a"],
  ["off", "one"],
  ["emit", "a", 2],
  ["count", "a"],
]);
await bus("off and on during an emit", [
  ["on", "a", "one", [["off", "two"], ["on", "a", "late", [], null, false]], null, false],
  ["on", "a", "two", [], null, false],
  ["emit", "a", 1],
  ["emit", "a", 2],
  ["shutdown"],
]);

// ---------------------------------------------------------------------------------------------
// What an independent check found, each as the input that showed it.

await program(
  "a timer counts from the moment it is armed",
  tasks({}, [["immediate"], ["timer", 10, "ten", []], ["busy", 6], ["timer", 7, "seven", []], ["sleep", 20]]),
);
await program(
  "synchronous work before a timer is armed does not bring it closer",
  tasks({}, [
    ["immediate"],
    ["busy", 15],
    ["timer", 10, "late", []],
    ["immediate"],
    ["log", "one turn on"],
    ["sleep", 12],
  ]),
);
await program(
  "a wait that was given up leaves no wake behind: setImmediate",
  tasks(
    {
      t: [["abortable", "a", "s"], ["immediate"], ["log", "after the immediate"]],
      e: [["immediate"], ["log", "earlier immediate"]],
    },
    [
      ["defer", "a"],
      ["start", "t", "pt"],
      ["start", "e", "pe"],
      ["abort", "s"],
      ["yield"],
      ["yield"],
      ["resolve", "a"],
      ["yield"],
      ["log", "m0"],
      ["yield"],
      ["log", "m1"],
      ["yield"],
      ["log", "m2"],
      ["sleep", 20],
    ],
  ),
);
await program(
  "a wait that was given up takes no place in the queue",
  tasks({ t: [["abortable", "a", "s"], ["await", "b"]], x: [["await", "x"]] }, [
    ["defer", "a"],
    ["defer", "b"],
    ["defer", "x"],
    ["start", "t", "pt"],
    ["start", "x", "px"],
    ["abort", "s"],
    ["yield"],
    ["yield"],
    ["yield"],
    ["resolve", "a"],
    ["resolve", "x"],
    ["resolve", "b"],
    ["sleep", 5],
  ]),
);
await program(
  "waiters of a promise settled from outside resume in one run of microtasks",
  tasks({ a: [["await", "p"], ["yield"]], b: [["await", "p"], ["yield"]] }, [
    ["defer", "p"],
    ["start", "a", "pa"],
    ["start", "b", "pb"],
    ["outside", "p"],
    ["sleep", 20],
  ]),
);
await program(
  "an unhandled failure is reported after the microtasks",
  tasks({ c: [["yield"], ["yield"]] }, [["start", "c", "pc"], ["fail", "boom"], ["log", "sync"], ["sleep", 5]]),
);
await program(
  "a listener that throws in a timer is reported before the microtasks",
  tasks({ c: [["yield"], ["yield"]] }, [
    ["timer", 1, "t", [["start", "c", "pc"], ["boom", "x"], ["log", "sync"]]],
    ["sleep", 20],
  ]),
);
await program(
  "a listener that throws in a microtask is reported after the microtasks",
  tasks({ c: [["yield"], ["yield"], ["yield"], ["yield"]] }, [
    ["start", "c", "pc"],
    ["yield"],
    ["boom", "x"],
    ["log", "sync"],
    ["sleep", 5],
  ]),
);
await program(
  "failures and thrown listeners of one run of microtasks, in their order",
  tasks({ c: [["yield"], ["yield"]] }, [
    ["start", "c", "pc"],
    ["fail", "one"],
    ["boom", "x"],
    ["fail", "two"],
    ["boom", "y"],
    ["sleep", 5],
  ]),
);
await program(
  "an immediate queued by an immediate waits for the timers that are due",
  tasks({ b: [["immediate"]] }, [
    ["immediate"],
    ["start", "b", "pb"],
    ["timer", 1, "due", []],
    ["busy", 10],
    ["log", "first ends"],
    ["sleep", 15],
  ]),
);
await program(
  "immediates run in the order they were set, and what one sets waits a turn",
  tasks({}, [
    ["immediateDo", "one", [["immediateDo", "three", []], ["timer", 1, "due", []], ["busy", 10]]],
    ["immediateDo", "two", []],
    ["sleep", 15],
  ]),
);
await program(
  "a fraction of a millisecond is cut off the delay",
  tasks({}, [
    ["immediate"],
    ["timer", 1.5, "a", []],
    ["timer", 1, "b", []],
    ["timer", 2.9, "c", []],
    ["timer", 2, "d", []],
    ["sleep", 20],
  ]),
);
await program(
  "late timers of one delay fire together, before an earlier deadline of another",
  tasks({}, [
    ["immediate"],
    ["timer", 10, "a1", []],
    ["timer", 14, "b", []],
    ["busy", 8],
    ["timer", 10, "a2", []],
    ["busy", 15],
    ["sleep", 10],
  ]),
);
await program(
  "microtasks run between two timers of one delay",
  tasks({ c: [["yield"], ["log", "tick"]] }, [
    ["timer", 2, "a", [["start", "c", "pc"]]],
    ["timer", 2, "b", []],
    ["busy", 10],
    ["sleep", 20],
  ]),
);
await program(
  "a race over settled promises is settled before anyone awaits it",
  tasks({ l: [["yield"], ["log", "m0"], ["yield"], ["log", "m1"], ["yield"], ["log", "m2"]] }, [
    ["defer", "p"],
    ["resolve", "p"],
    ["raceNow", "r", ["p"]],
    ["yield"],
    ["yield"],
    ["yield"],
    ["yield"],
    ["yield"],
    ["start", "l", "pl"],
    ["awaitRace", "r"],
    ["log", "raced"],
    ["sleep", 5],
  ]),
);
await program(
  "a race stored before its winner settles and awaited after",
  tasks({ l: [["yield"], ["log", "m0"], ["yield"], ["log", "m1"]] }, [
    ["defer", "p"],
    ["defer", "q"],
    ["raceNow", "r", ["q", "p"]],
    ["resolve", "p"],
    ["resolve", "q"],
    ["start", "l", "pl"],
    ["awaitRace", "r"],
    ["log", "raced"],
    ["sleep", 5],
  ]),
);

for (const [name, delay] of [
  ["negative", -1],
  ["not a number", "NaN"],
  ["a fraction", 1.5],
  ["past 32 bits", 4294967296],
  ["far past 32 bits", 5000000000],
  ["huge", 1e21],
  ["infinite", "Infinity"],
  ["zero", 0],
  ["past the longest timer", 3000000000],
  ["the largest accepted", 4294967295],
] as const) {
  await cancel(`a timeout signal of a delay that is ${name}`, [["timeout", "t", delay], ["state"]]);
}

/** The bus with the logger itself watched, and a clock the case sets. */
async function runWindow(steps: [number, string][]): Promise<string[]> {
  const out: string[] = [];
  const logger = createLogger("debug", join(tmpdir(), "bus.log"));
  for (const level of ["warn", "debug"] as const) {
    (logger as any)[level] = (_message: string, meta: { event: string; error: string }) => {
      out.push(`${level} ${meta.event} ${meta.error}`);
    };
  }
  const bus = new TypedEventBus<Record<string, number>>();
  const fails = () => {
    throw new Error("failed");
  };
  bus.on("a", fails);
  bus.on("b", fails);
  const clock = Date.now;
  for (const [at, event] of steps) {
    Date.now = () => at;
    bus.emit(event, 0);
  }
  Date.now = clock;
  await drain();
  return out;
}
const window = (name: string, steps: [number, string][]) =>
  record.caseAsync(name, "window", steps, () => runWindow(steps));

await window("one warning a minute for each event", [
  [0, "a"],
  [59999, "a"],
  [60000, "a"],
  [60001, "b"],
  [119999, "a"],
  [120000, "a"],
  [120001, "b"],
]);
await window("a clock that goes back", [
  [100000, "a"],
  [10, "a"],
  [159999, "a"],
  [160000, "a"],
  [-1000000, "a"],
]);

await program(
  "a wait given up in a function does not end its next setImmediate",
  tasks({ t: [["giveUpThen", "a", "s", null]], e: [["immediate"], ["log", "earlier immediate"]] }, [
    ["defer", "a"],
    ["start", "t", "pt"],
    ["start", "e", "pe"],
    ["abort", "s"],
    ["yield"],
    ["yield"],
    ["resolve", "a"],
    ["yield"],
    ["log", "m0"],
    ["yield"],
    ["log", "m1"],
    ["sleep", 10],
  ]),
);
await program(
  "a wait given up in a function takes no place for its next await",
  tasks({ t: [["giveUpThen", "a", "s", "b"]], x: [["await", "x"]] }, [
    ["defer", "a"],
    ["defer", "b"],
    ["defer", "x"],
    ["start", "t", "pt"],
    ["start", "x", "px"],
    ["abort", "s"],
    ["yield"],
    ["yield"],
    ["yield"],
    ["resolve", "a"],
    ["resolve", "x"],
    ["resolve", "b"],
    ["sleep", 5],
  ]),
);
await program(
  "an abort wins over work that settled just before it",
  tasks({ t: [["abortable", "a", "s"]] }, [
    ["defer", "a"],
    ["start", "t", "pt"],
    // One callback, so no microtask runs between the two.
    ["immediateDo", "both", [["resolve", "a"], ["abort", "s"]]],
    ["sleep", 5],
  ]),
);

record.write();

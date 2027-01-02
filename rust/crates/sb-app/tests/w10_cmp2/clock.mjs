// Preloaded into the original in the clock comparison. The clock starts at `SB_CLOCK_START`
// (epoch ms) and runs at `SB_CLOCK_RATE` of the real rate (1, less on a loaded machine); the test
// moves it ahead by writing
// `<total jumped ms> <number>` to the file `SB_CLOCK_FILE`, answered in `<file>.ack` with
// `<number> <time>`. A third word is the milliseconds the wall clock alone is ahead: a machine
// whose timers did not count while it slept (W12-CMP4). A jump is what a machine that slept sees: every timer that is then due
// fires once, in the order of Node's lists, and an interval is armed again from the start of its
// callback. The timers Node arms inside itself (`timeout` of `child_process`) are not moved.
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import timers from "node:timers";
import timersPromises from "node:timers/promises";
import util from "node:util";

const real = {
  now: Date.now,
  performance: performance.now.bind(performance),
  setTimeout: globalThis.setTimeout,
  clearTimeout: globalThis.clearTimeout,
  setInterval: globalThis.setInterval,
};
const file = process.env.SB_CLOCK_FILE;
const start = process.env.SB_CLOCK_START === undefined ? undefined : Number(process.env.SB_CLOCK_START);

if (file !== undefined && start !== undefined) install();

function install() {
  const rate = Number(process.env.SB_CLOCK_RATE ?? 1);
  const since = real.now();
  let jumped = 0;
  /** What the wall clock alone is ahead. */
  let slept = 0;
  /** Milliseconds as the timers count them: whole ones. */
  const mono = () => Math.floor(real.performance() * rate) + jumped;
  const now = () => start + (real.now() - since) * rate + jumped + slept;

  const Real = Date;
  Real.now = () => Math.floor(now());
  globalThis.Date = new Proxy(Real, {
    construct: (target, args, as) => Reflect.construct(target, args.length ? args : [Real.now()], as),
    apply: () => new Real(Real.now()).toString(),
  });
  Real.prototype.constructor = globalThis.Date;

  /** The armed timers as Node keeps them: one list per delay, which stays where its first timer
   * put it until it is looked at, and is as old as its last look. */
  const lists = new Map();
  /** The armed timers by their number, those of a jump that have yet to fire too. */
  const armed = new Map();
  let serial = 0;
  const first = (list) => list.timers.values().next().value;
  const drop = (after) => {
    if (lists.get(after)?.timers.size === 0) lists.delete(after);
  };

  /** Takes out what Node fires at `at`, in its order. */
  const due = (at) => {
    const out = [];
    for (;;) {
      let next;
      for (const list of lists.values()) {
        if (!next || list.expiry < next.expiry || (list.expiry === next.expiry && list.id < next.id)) next = list;
      }
      if (!next || next.expiry > at) return out;
      const head = first(next);
      if (!head) {
        lists.delete(next.after);
      } else if (head.due > at) {
        next.expiry = head.due;
        next.id = ++serial;
      } else {
        next.timers.delete(head);
        out.push(head);
      }
    }
  };

  // Node's clamp: no number or out of range is 1. The real function says so on stderr.
  const delay = (ms) => {
    const after = Number(ms);
    if (after >= 1 && after <= 2147483647) return Math.trunc(after);
    if (ms !== undefined) real.clearTimeout(real.setTimeout(() => {}, ms));
    return 1;
  };

  class Timer {
    constructor(callback, ms, args, repeat) {
      Object.assign(this, { callback, args, repeat, after: delay(ms), refed: true, cleared: false });
      this.id = ++serial;
      this.arm(mono());
    }
    arm(from) {
      const { after } = this;
      this.due = from + after;
      if (!lists.has(after)) lists.set(after, { after, expiry: this.due, id: ++serial, timers: new Set() });
      lists.get(after).timers.add(this);
      armed.set(this.id, this);
      this.start(Math.max(1, this.due - mono()));
    }
    start(wait) {
      real.clearTimeout(this.handle);
      // A slowed clock can make the real wait longer than a timer of Node holds.
      const needed = Math.ceil(wait / rate);
      this.handle =
        needed <= 2147483647
          ? real.setTimeout(() => this.fire(), needed)
          : real.setTimeout(() => this.start(Math.max(1, this.due - mono())), 2147483647);
      if (!this.refed) this.handle.unref();
    }
    fire() {
      const started = mono();
      this.leave();
      try {
        this.callback.apply(this, this.args);
      } finally {
        if (this.repeat && !this.cleared) this.arm(started);
        drop(this.after);
      }
    }
    leave() {
      armed.delete(this.id);
      lists.get(this.after)?.timers.delete(this);
    }
    clear() {
      this.cleared = true;
      this.leave();
      // Node leaves the empty list of an `unref`ed timer where it is.
      if (this.refed) drop(this.after);
      real.clearTimeout(this.handle);
    }
    ref() {
      this.refed = true;
      this.handle.ref();
      return this;
    }
    unref() {
      this.refed = false;
      this.handle.unref();
      return this;
    }
    hasRef() {
      return this.refed;
    }
    refresh() {
      if (!this.cleared) {
        this.leave();
        this.arm(mono());
      }
      return this;
    }
    close() {
      this.clear();
      return this;
    }
    [Symbol.toPrimitive]() {
      return this.id;
    }
    [Symbol.dispose]() {
      this.clear();
    }
  }

  const check = (callback) => {
    if (typeof callback !== "function") {
      // The error of the real function.
      real.clearTimeout(real.setTimeout(callback, 0));
    }
  };
  const setTimeoutFake = (callback, ms, ...args) => {
    check(callback);
    return new Timer(callback, ms, args, false);
  };
  const setIntervalFake = (callback, ms, ...args) => {
    check(callback);
    return new Timer(callback, ms, args, true);
  };
  const clear = (timer) => {
    if (timer instanceof Timer) return timer.clear();
    if (typeof timer === "number" || typeof timer === "string") {
      return armed.get(Number(timer))?.clear();
    }
    return real.clearTimeout(timer);
  };

  // `setTimeout` of `node:timers/promises`, which rejects when its signal is aborted.
  const sleeps = (ms, value, options = {}) =>
    new Promise((resolve, reject) => {
      const { signal, ref = true } = options;
      const aborted = () =>
        Object.assign(new Error("The operation was aborted", { cause: signal?.reason }), {
          name: "AbortError",
          code: "ABORT_ERR",
        });
      if (signal?.aborted) return reject(aborted());
      const stop = () => {
        timer.clear();
        reject(aborted());
      };
      const timer = new Timer(
        () => {
          signal?.removeEventListener("abort", stop);
          resolve(value);
        },
        ms,
        [],
        false,
      );
      if (!ref) timer.unref();
      signal?.addEventListener("abort", stop, { once: true });
    });

  setTimeoutFake[util.promisify.custom] = sleeps;

  const realTimeout = AbortSignal.timeout;
  AbortSignal.timeout = (ms) => {
    // The error of the real function.
    if (!Number.isInteger(ms) || ms < 0 || ms > 4294967295) return realTimeout.call(AbortSignal, ms);
    const controller = new AbortController();
    const late = () => new DOMException("The operation was aborted due to timeout", "TimeoutError");
    new Timer(() => controller.abort(late()), ms, [], false).unref();
    return controller.signal;
  };

  Object.assign(globalThis, {
    setTimeout: setTimeoutFake,
    setInterval: setIntervalFake,
    clearTimeout: clear,
    clearInterval: clear,
  });
  Object.assign(timers, {
    setTimeout: setTimeoutFake,
    setInterval: setIntervalFake,
    clearTimeout: clear,
    clearInterval: clear,
  });
  timersPromises.setTimeout = sleeps;
  syncBuiltinESMExports();

  /** Moves the clock and starts every timer again: the due ones in one real list of 1 ms, in
   * the order Node fires them, then the rest for what is left. */
  function move(total) {
    // The looks Node has taken by now, from which the age of a list counts.
    const late = due(mono());
    jumped = total;
    const at = mono();
    late.push(...due(at));
    for (const timer of late) timer.start(1);
    for (const { timers } of lists.values()) {
      for (const timer of timers) timer.start(Math.max(1, timer.due - at));
    }
  }

  let seen = "";
  const look = real.setInterval(() => {
    let said;
    try {
      said = fs.readFileSync(file, "utf8");
    } catch {
      return;
    }
    if (said === seen) return;
    seen = said;
    const [total, number, asleep = 0] = said.split(" ").map(Number);
    slept = asleep;
    // A wall clock that moves alone arms no timer anew.
    if (total !== jumped) move(total);
    fs.writeFileSync(`${file}.tmp`, `${number} ${Math.floor(now())}`);
    fs.renameSync(`${file}.tmp`, `${file}.ack`);
  }, 10);
  look.unref();
}

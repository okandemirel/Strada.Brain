// Preloaded into the original in the clock comparison. The clock starts at `SB_CLOCK_START`
// (epoch ms) and runs at the real rate; the test moves it ahead by writing
// `<total jumped ms> <number>` to the file `SB_CLOCK_FILE`, answered in `<file>.ack` with
// `<number> <time>`. A jump is what a machine that slept sees: every timer that is then due
// fires once, by lists as libuv has them (one list per delay, in the order their heads expire),
// and an interval is armed again from the start of its callback.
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
  const wall = start - real.now();
  let jumped = 0;
  /** Milliseconds as the timers count them. */
  const mono = () => real.performance() + jumped;
  const now = () => real.now() + wall + jumped;

  const Real = Date;
  Real.now = () => Math.floor(now());
  globalThis.Date = new Proxy(Real, {
    construct: (target, args, as) => Reflect.construct(target, args.length ? args : [Real.now()], as),
    apply: () => new Real(Real.now()).toString(),
  });
  Real.prototype.constructor = globalThis.Date;

  /** The armed timers. */
  const armed = new Set();
  let serial = 0;

  // Node's clamp: no number or out of range is 1.
  const delay = (ms) => {
    const after = Number(ms);
    return after >= 1 && after <= 2147483647 ? Math.trunc(after) : 1;
  };

  class Timer {
    constructor(callback, ms, args, repeat) {
      Object.assign(this, { callback, args, repeat, after: delay(ms), refed: true, cleared: false });
      this.id = ++serial;
      this.arm(mono());
    }
    arm(from, wait) {
      this.due = from + this.after;
      this.order = ++serial;
      armed.add(this);
      this.handle = real.setTimeout(() => this.fire(), wait ?? this.after);
      if (!this.refed) this.handle.unref();
    }
    fire() {
      armed.delete(this);
      const started = mono();
      try {
        this.callback.apply(this, this.args);
      } finally {
        if (this.repeat && !this.cleared && !armed.has(this)) this.arm(started);
      }
    }
    clear() {
      this.cleared = true;
      armed.delete(this);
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
        real.clearTimeout(this.handle);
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
      for (const one of armed) if (one.id === Number(timer)) return one.clear();
      return undefined;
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

  /** Arms every timer again for the moved clock: the due ones in the order libuv fires them. */
  function wake() {
    const at = mono();
    const lists = new Map();
    for (const timer of [...armed].sort((a, b) => a.order - b.order)) {
      real.clearTimeout(timer.handle);
      const list = lists.get(timer.after) ?? { expiry: timer.due, first: timer.order, items: [] };
      list.expiry = Math.min(list.expiry, timer.due);
      list.items.push(timer);
      lists.set(timer.after, list);
    }
    const ordered = [...lists.values()].sort((a, b) => a.expiry - b.expiry || a.first - b.first);
    // The due ones first, in one real list of 1 ms; then the rest for what is left.
    for (const later of [false, true]) {
      for (const list of ordered) {
        for (const timer of list.items) {
          if (timer.due > at !== later) continue;
          const wait = later ? Math.max(1, Math.ceil(timer.due - at)) : 1;
          timer.handle = real.setTimeout(() => timer.fire(), wait);
          if (!timer.refed) timer.handle.unref();
        }
      }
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
    const [total, number] = said.split(" ").map(Number);
    jumped = total;
    wake();
    fs.writeFileSync(`${file}.tmp`, `${number} ${Math.floor(now())}`);
    fs.renameSync(`${file}.tmp`, `${file}.ack`);
  }, 10);
  look.unref();
}

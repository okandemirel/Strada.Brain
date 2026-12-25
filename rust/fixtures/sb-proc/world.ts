// Drives `src` for the recordings: real commands in a scratch folder ($T), and scripted children
// in place of `spawn`, `execFile` and `process.kill`. The Rust side (tests/common) interprets the
// same scenarios.
import { createRequire, syncBuiltinESMExports } from "node:module";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";

const require = createRequire(import.meta.url);
const cp = require("node:child_process");
const fs = require("node:fs");
const real = { spawn: cp.spawn, execFile: cp.execFile, kill: process.kill.bind(process), existsSync: fs.existsSync };

/** Set while a scripted scenario runs; the patched functions answer from it. */
let fake: any;
cp.spawn = (...args: any[]) => (fake ? fake.spawn(...args) : (real.spawn as any)(...args));
cp.execFile = (...args: any[]) => (fake ? fake.execFile(...args) : (real.execFile as any)(...args));
fs.existsSync = (path: string) => (fake ? fake.exists(path) : real.existsSync(path));
(process as any).kill = (pid: number, signal?: any) => (fake ? fake.kill(pid, signal) : real.kill(pid, signal));
syncBuiltinESMExports();

const { runProcess } = await import("../../../src/utils/process-runner.js");
const { execFileNoThrow } = await import("../../../src/utils/execFileNoThrow.js");
const posixBounded = await import("../../../src/daemon/deployment/bounded-process.js");
// The module reads the platform once, as it loads: a second copy loaded "on Windows".
const hostPlatform = Object.getOwnPropertyDescriptor(process, "platform")!;
Object.defineProperty(process, "platform", { ...hostPlatform, value: "win32" });
const windowsBounded = await import(new URL("../../../src/daemon/deployment/bounded-process.ts?win32", import.meta.url).href);
Object.defineProperty(process, "platform", hostPlatform);

export type Scenario = Record<string, any>;

/** The time of a short run is the machine's; past four seconds it says which timer fired. */
const seconds = (since: number) => {
  const ms = Date.now() - since;
  return ms < 4000 ? "short" : Math.round(ms / 1000);
};
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const thrown = (error: any) => ({ name: error.name, message: error.message, code: error.code });

/** `$T` for the scenario's folder, in every string. */
function deep(value: any, change: (s: string) => string): any {
  if (typeof value === "string") return change(value);
  if (Array.isArray(value)) return value.map((item) => deep(item, change));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [change(k), deep(v, change)]));
  }
  return value;
}

function boundedResult(result: any) {
  const { error, ...rest } = result;
  return error ? { ...rest, error: thrown(error) } : rest;
}

function call(scenario: any, extra: { signal?: AbortSignal; onSpawn?: (child: any) => void }): Promise<any> {
  const o = scenario.options;
  const env = o.env ? Object.fromEntries(o.env.map(([k, v]: any) => [k, v ?? undefined])) : undefined;
  if (scenario.fn === "run") {
    return runProcess({
      command: o.command, args: o.args, cwd: o.cwd, timeoutMs: num(o.timeoutMs),
      ...(env ? { env } : {}),
      ...(o.maxOutput === undefined ? {} : { maxOutput: num(o.maxOutput) }),
      ...(extra.signal ? { signal: extra.signal } : {}),
    }).then(({ durationMs, ...result }) => result);
  }
  if (scenario.fn === "exec") {
    return execFileNoThrow(
      o.command, o.args,
      o.timeoutMs === undefined ? undefined : num(o.timeoutMs),
      o.extraEnv ? Object.fromEntries(o.extraEnv) : undefined,
      o.cwd === undefined ? {} : { cwd: o.cwd },
    );
  }
  const { runBoundedProcess } = scenario.platform === "win32" ? windowsBounded : posixBounded;
  return runBoundedProcess({
    command: o.command, ...(o.args ? { args: o.args } : {}), cwd: o.cwd, timeoutMs: num(o.timeoutMs),
    maxOutputChars: num(o.maxOutputChars),
    ...(env ? { env } : {}),
    ...(o.killTreeOnExit ? { killTreeOnExit: true } : {}),
    ...(extra.onSpawn ? { onSpawn: extra.onSpawn } : {}),
  }).then(boundedResult);
}

/** NaN and the infinities as JSON holds them. */
const num = (value: any): number => (typeof value === "string" ? Number(value) : value);

/** A real command. */
export async function runReal(scenario: Scenario): Promise<unknown> {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "sb-proc-")));
  try {
    for (const [name, content, mode] of scenario.files ?? []) {
      if (content === null) mkdirSync(join(dir, name));
      else writeFileSync(join(dir, name), content);
      chmodSync(join(dir, name), mode);
    }
    const s = deep(scenario, (text) => text.replaceAll("$T", dir));
    const controller = new AbortController();
    if (s.abortAfterMs === 0) controller.abort();
    const started = Date.now();
    const seen: any[] = [];
    try {
      const running = call(s, {
        ...(s.abortAfterMs === undefined ? {} : { signal: controller.signal }),
        ...(s.onSpawn ? {
          onSpawn: (child: any) => {
            seen.push(["onSpawn", typeof child.pid]);
            if (s.onSpawn === "throw") throw new Error("refused by onSpawn");
            if (s.onSpawn === "kill") child.kill("SIGKILL");
          },
        } : {}),
      });
      if (s.abortAfterMs > 0) setTimeout(() => controller.abort(), s.abortAfterMs);
      seen.push(["result", await running]);
    } catch (error) {
      seen.push(["reject", thrown(error)]);
    }
    seen.push(["seconds", seconds(started)]);
    if (s.waitMs) await sleep(s.waitMs);
    for (const name of s.look ?? []) seen.push(["exists", name, real.existsSync(join(dir, name))]);
    return deep(JSON.parse(JSON.stringify(seen)), (text) => text.replaceAll(dir, "$T"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** Scripted children: what the file asks of the system, in order. */
export async function runScripted(scenario: Scenario): Promise<unknown> {
  const log: any[] = [];
  const started = Date.now();
  const controller = new AbortController();
  const child: any = Object.assign(new EventEmitter(), {
    pid: scenario.pid === null ? undefined : (scenario.pid ?? 4321),
    stdout: new PassThrough(),
    stderr: new PassThrough(),
    kill: (signal: string) => {
      log.push(["child.kill", signal, seconds(started)]);
      void play(scenario.on?.[`child.kill:${signal}`]);
      if (scenario.killRefused) child.emit("error", Object.assign(new Error("kill EPERM"), { code: "EPERM" }));
      return !scenario.killRefused;
    },
  });
  async function play(steps: any[] | undefined) {
    for (const [op, a, b] of steps ?? []) {
      if (op === "sleep") await sleep(a);
      else await new Promise((done) => setImmediate(done));
      if (op === "out") child.stdout.write(Buffer.from(a, "hex"));
      else if (op === "err") child.stderr.write(Buffer.from(a, "hex"));
      else if (op === "end") (a === "out" ? child.stdout : child.stderr).end();
      else if (op === "exit") child.emit("exit", a, b);
      else if (op === "close") child.emit("close", a, b);
      else if (op === "error") child.emit("error", Object.assign(new Error(b), { code: a }));
      else if (op === "abort") controller.abort();
    }
  }
  const platform = Object.getOwnPropertyDescriptor(process, "platform")!;
  const execPath = process.execPath;
  const roots = ["SystemRoot", "SYSTEMROOT", "windir"];
  Object.defineProperty(process, "platform", { ...platform, value: scenario.platform ?? "linux" });
  if (scenario.execPath) process.execPath = scenario.execPath;
  for (const [key, value] of scenario.hostEnv ?? []) process.env[key] = value;
  fake = {
    spawn: (command: string, args: string[], options: any) => {
      log.push(["spawn", command, args, {
        cwd: options.cwd ?? null,
        detached: options.detached ?? false,
        windowsHide: options.windowsHide ?? false,
        stdio: options.stdio === "ignore" ? "ignore" : options.stdio.join(","),
        env: options.env ? Object.entries(options.env).filter(([, v]) => v !== undefined) : null,
      }]);
      if (command === "taskkill") {
        if (scenario.taskkill === "throw") throw new Error("spawn EPERM");
        const killer: any = new EventEmitter();
        if (scenario.taskkill === "error") setImmediate(() => killer.emit("error", new Error("spawn taskkill ENOENT")));
        else void play(scenario.on?.taskkill);
        return killer;
      }
      if (scenario.spawnThrows) {
        throw Object.assign(new Error(scenario.spawnThrows[1]), { code: scenario.spawnThrows[0] });
      }
      void play(scenario.steps);
      return child;
    },
    execFile: (command: string, args: string[], options: any, done: (e: any) => void) => {
      log.push(["execFile", command, args, seconds(started)]);
      if (scenario.taskkill === "throw") throw new Error("spawn EPERM");
      setImmediate(() => {
        if (scenario.taskkill === "error") done(Object.assign(new Error("spawn taskkill.exe ENOENT"), { code: "ENOENT" }));
        else if (scenario.taskkill === "exit128") done(Object.assign(new Error("Command failed"), { code: 128 }));
        else done(null);
        void play(scenario.on?.taskkill);
      });
    },
    exists: (path: string) => {
      log.push(["exists", path]);
      return (scenario.present ?? []).includes(path);
    },
    kill: (pid: number, signal: string) => {
      log.push(["kill", Object.is(pid, -0) ? "-0" : pid, signal, seconds(started)]);
      void play(scenario.on?.[`kill:${signal}`]);
      if (scenario.killThrows) throw new Error("kill ESRCH");
      return true;
    },
  };
  try {
    if (scenario.abortedAtStart) controller.abort();
    const running = call(scenario, {
      ...(scenario.signal ? { signal: controller.signal } : {}),
      ...(scenario.onSpawn ? {
        onSpawn: () => {
          log.push(["onSpawn"]);
          if (scenario.onSpawn === "throw") throw new Error("refused by onSpawn");
        },
      } : {}),
    });
    try {
      const result = await running;
      log.push(["result", result, seconds(started)]);
    } catch (error) {
      log.push(["reject", thrown(error)]);
    }
    // What still happens after the answer.
    await sleep(scenario.afterMs ?? 30);
    return JSON.parse(JSON.stringify(log));
  } finally {
    fake = undefined;
    Object.defineProperty(process, "platform", platform);
    process.execPath = execPath;
    for (const key of roots) delete process.env[key];
  }
}

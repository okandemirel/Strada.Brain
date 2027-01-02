// The throwaway world a recorded scenario runs in: a config root and an install root, locks
// written from templates, and the original's calls made in them. `$T`, `$PID`, `$HOST`, `$NS`,
// `$LIVE` and `$DEAD` stand for what differs from machine to machine.
import { spawnSync, spawn, type ChildProcess } from "node:child_process";
import {
  lstatSync, statSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync,
} from "node:fs";
import { hostname, tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import {
  acquireRuntimeLock, installLockPath, legacyRuntimeLockPath, readRuntimeLockHolder, type AcquireResult,
} from "../../../src/core/runtime-lock.js";
import {
  operatorCredentialPath, publishOperatorCredential, readOperatorCredential, withdrawOperatorCredential,
} from "../../../src/core/operator-credential.js";

/** A pid no supported system gives out. */
export const DEAD = 134217728;
export type Step = [string, ...unknown[]];

const word = (text: string) =>
  new RegExp(`(?<![\\w-])${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?![\\w-])`, "g");

const logs: unknown[] = [];
const logger = {
  info: (message: string, meta: unknown) => logs.push(["info", message, JSON.parse(JSON.stringify(meta))]),
  debug: (message: string, meta: unknown) => logs.push(["debug", message, JSON.parse(JSON.stringify(meta))]),
} as never;

// The Windows recorder's narrowed PATH leaves out the PowerShell that tells when a process started.
if (process.platform === "win32") process.env.PATH += `;${process.env.SystemRoot}\\System32\\WindowsPowerShell\\v1.0`;

if (process.platform === "win32") {
  const dir = mkdtempSync(join(tmpdir(), "probe-"));
  symlinkSync("loop", join(dir, "loop"), "file");
  const said = (call: () => unknown) => { try { call(); return "ok"; } catch (e) { return (e as { code?: string }).code; } };
  for (const below of ["loop", "loop\\c", "loop\\c\\d"]) {
    const at = join(dir, below);
    console.error("PROBE", below, "mkdir", said(() => mkdirSync(at)), "stat", said(() => statSync(at)), "sync", said(() => mkdirSync(at, { recursive: true })));
  }
  const user = `C:\\Users\\${process.env.USERNAME}`;
  for (const [name, over] of [["asis", {}], ["profile", { USERPROFILE: user }], ["modules", { PSModulePath: undefined }], ["local", { LOCALAPPDATA: `${user}\\AppData\\Local`, APPDATA: `${user}\\AppData\\Roaming`, USERPROFILE: user }], ["path", { PATH: `${process.env.PATH};C:\\Windows\\System32\\Wbem` }]] as [string, Record<string, string | undefined>][]) {
    const env = { ...process.env, ...over };
    for (const [k, v] of Object.entries(over)) if (v === undefined) delete env[k];
    const began = Date.now();
    const p = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `(Get-Process -Id ${process.pid}).StartTime.ToUniversalTime().ToString('o')`], { env, encoding: "utf-8", timeout: 60_000 });
    console.error("PROBE", name, Date.now() - began, p.status);
  }
}

export function world() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sbi-")));
  /** The root spelled from the working directory, whatever that is. */
  const fromHere = relative(process.cwd(), "/") + root;
  let install = join(root, "install");
  let config = join(root, "config");
  mkdirSync(install);
  mkdirSync(config);
  // Windows has no `sleep`.
  const live: ChildProcess = process.platform === "win32"
    ? spawn(process.execPath, ["-e", "setTimeout(() => {}, 600_000)"], { stdio: "ignore" })
    : spawn("sleep", ["600"], { stdio: "ignore" });
  const results: AcquireResult[] = [];
  const written = new Map<string, string>();
  const paths: Record<string, () => string> = {
    primary: () => installLockPath(config, install, "runtime"),
    legacy: () => legacyRuntimeLockPath(install),
    recovery: () => `${installLockPath(config, install, "runtime")}.recovery`,
    legacyRecovery: () => `${legacyRuntimeLockPath(install)}.recovery`,
    credential: () => operatorCredentialPath(config, install),
  };
  const at = (name: string): string => paths[name]?.() ?? join(root, name);
  let ownNs: string | undefined;

  async function learnIdentity(): Promise<void> {
    const r = await acquireRuntimeLock({ installRoot: join(root, "id"), configRoot: join(root, "id"), channelType: "id" });
    if (!r.acquired) throw new Error("no identity");
    ownNs = (JSON.parse(readFileSync(installLockPath(join(root, "id"), join(root, "id"), "runtime"), "utf-8")) as { pidNamespace?: string }).pidNamespace;
    await r.release();
    rmSync(join(root, "id"), { recursive: true, force: true });
  }

  const fill = (text: string) => text
    .replaceAll("$PID", String(process.pid))
    .replaceAll("$LIVE", String(live.pid))
    .replaceAll("$DEAD", String(DEAD))
    .replaceAll("$HOST", hostname())
    .replaceAll("$NS", ownNs ?? "none")
    .replaceAll("$REL", fromHere)
    .replaceAll("$T", root);

  const mask = (text: string) => {
    let out = text
      .replace(/"token":"[0-9a-f]{16}"/g, '"token":"$TOKEN"')
      .replace(/"startedAtIso":"(?!2026-01-01)\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"/g, '"startedAtIso":"$ISO"')
      .replace(/"processStartedAtMs":\d+(\.\d+)?/g, '"processStartedAtMs":"$STARTED"')
      .replace(/"processBootStart":"[0-9a-f-]{36}:\d+"/g, '"processBootStart":"$BOOT"');
    if (ownNs) out = out.replaceAll(ownNs, "$NS");
    return out
      .replaceAll(fromHere, "$REL")
      .replaceAll(root, "$T")
      // Whole words only: a pid can have the digits of a year.
      .replace(word(String(process.pid)), "$$PID")
      .replace(word(String(live.pid)), "$$LIVE")
      .replace(word(hostname()), "$$HOST")
      .replace(/[0-9a-f]{16}(?=\.(runtime|operator|update))/g, "$KEY")
      .replace(/\$PID\.[0-9a-f]{8}\.tmp/g, "$PID.$HEX.tmp");
  };
  /** A value with the machine's own numbers and texts replaced, property by property. */
  const show = (value: unknown): unknown => {
    if (value === undefined) return null;
    if (value === process.pid) return "$PID";
    if (value === live.pid) return "$LIVE";
    if (typeof value === "string") return mask(value);
    if (Array.isArray(value)) return value.map(show);
    if (value === null || typeof value !== "object") return value;
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      if (item === undefined) continue;
      out[key] = key === "token" && typeof item === "string" && /^[0-9a-f]{16}$/.test(item) ? "$TOKEN"
        : key === "startedAtIso" && /^\d{4}-\d\d-\d\dT[\d:.]+Z$/.test(String(item)) && !String(item).startsWith("2026-01-01") ? "$ISO"
        : key === "processStartedAtMs" && typeof item === "number" ? "$STARTED"
        : key === "processBootStart" && /^[0-9a-f-]{36}:\d+$/.test(String(item)) ? "$BOOT"
        : show(item);
    }
    return out;
  };

  /** Every file and folder below the two roots: what it holds, and its mode for a file. */
  function listing(): unknown[] {
    const out: unknown[] = [];
    const walk = (dir: string) => {
      // Two claims in the making differ by chance alone in their names: by what they hold, then.
      const key = (name: string) => mask(join(dir, name));
      const held = (name: string) => mask(readFileSync(join(dir, name), "utf-8"));
      const names = readdirSync(dir).sort();
      for (let at = 1; at < names.length; at++) {
        for (let i = at; i > 0; i--) {
          const [before, after] = [names[i - 1]!, names[i]!];
          if (key(before) === key(after) && held(after) < held(before)) [names[i - 1], names[i]] = [after, before];
        }
      }
      for (const name of names) {
        const path = join(dir, name);
        const stat = lstatSync(path);
        if (stat.isDirectory()) {
          out.push([mask(path) + "/"]);
          walk(path);
        } else if (stat.isSymbolicLink()) {
          out.push([mask(path), `-> ${mask(readlinkSync(path))}`]);
        } else {
          out.push([mask(path), mask(readFileSync(path, "utf-8")), stat.mode & 0o777]);
        }
      }
    };
    walk(root);
    return out;
  }

  const view = (r: AcquireResult) => r.acquired
    ? { acquired: true }
    : show({ acquired: false, holder: r.holder, local: r.local, recoveryFile: r.recoveryFile ?? null });

  async function acquire(channel: string, inner: { afterJudging?: Step[]; beforePublish?: Step[] }, seen: unknown[]): Promise<void> {
    const hook = (steps: Step[] | undefined, name: string) => steps && (async () => {
      seen.push(["pause", name]);
      for (const s of steps) await step(s, seen);
    });
    try {
      const r = await acquireRuntimeLock({
        installRoot: install,
        configRoot: config,
        channelType: channel,
        logger,
        pauses: { afterJudging: hook(inner.afterJudging, "afterJudging"), beforePublish: hook(inner.beforePublish, "beforePublish") },
      });
      results.push(r);
      seen.push(["acquire", channel, view(r)]);
    } catch (error) {
      const e = error as NodeJS.ErrnoException;
      seen.push(["acquire", channel, { error: mask(e.message).replace(/\.\d+\.[0-9a-f]{8}\.tmp/g, ".$PID.$HEX.tmp"), code: e.code ?? null }]);
    }
    for (const line of logs.splice(0)) seen.push(show(line));
  }

  async function step(s: Step, seen: unknown[]): Promise<void> {
    const [op, ...args] = s;
    switch (op) {
      case "write": {
        const [name, text, ageSeconds] = args as [string, string, number?];
        const path = at(name);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, fill(text), { mode: 0o644 });
        const when = new Date(Date.now() - (ageSeconds ?? 0) * 1000);
        utimesSync(path, when, when);
        break;
      }
      case "bytes": {
        // One character is one byte.
        const path = at(args[0] as string);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, Buffer.from(fill(args[1] as string), "latin1"), { mode: 0o644 });
        break;
      }
      case "deep": {
        // `text` with `$DEEP` as so many nested lists.
        const [name, text, depth] = args as [string, string, number];
        await step(["write", name, text.replace("$DEEP", "[".repeat(depth) + "]".repeat(depth))], seen);
        break;
      }
      case "symlink": {
        const path = at(args[0] as string);
        mkdirSync(dirname(path), { recursive: true });
        // Windows asks the target its kind, which a link to itself has none of.
        try {
          symlinkSync(fill(args[1] as string), path);
        } catch {
          symlinkSync(fill(args[1] as string), path, "file");
        }
        break;
      }
      case "roots":
        [install, config] = (args as string[]).map(fill) as [string, string];
        break;
      case "mkdir":
        mkdirSync(at(args[0] as string), { recursive: true });
        break;
      case "acquire":
        await acquire(args[0] as string, (args[1] as never) ?? {}, seen);
        break;
      case "release": {
        const r = results[args[0] as number]!;
        if (r?.acquired) await r.release();
        seen.push(["released", args[0]]);
        break;
      }
      case "holder": {
        const holder = await readRuntimeLockHolder({ installRoot: install, configRoot: config });
        seen.push(["holder", show(holder)]);
        break;
      }
      case "publish": {
        const [baseUrl, pid, token] = args as [string, number, string];
        try {
          const bytes = await publishOperatorCredential(at("credential"), { baseUrl, pid, token });
          written.set(token, bytes);
          seen.push(["published", bytes]);
        } catch (error) {
          const e = error as NodeJS.ErrnoException;
          seen.push(["published", { error: mask(e.message).replace(/\.(?:\d+|\$PID)\.\d+\.[0-9a-f]{8}\.tmp/g, ".$PID.$N.$HEX.tmp"), code: e.code ?? null }]);
        }
        break;
      }
      case "read": {
        const got = await readOperatorCredential(at((args[0] as string) ?? "credential"));
        seen.push(["read", show(got)]);
        break;
      }
      case "withdraw":
        seen.push(["withdrew", await withdrawOperatorCredential(at("credential"), written.get(args[0] as string) ?? "absent")]);
        break;
      case "list":
        seen.push(["list", listing()]);
        break;
      default:
        throw new Error(`unknown step ${op}`);
    }
  }

  return {
    async run(steps: Step[]): Promise<unknown[]> {
      const seen: unknown[] = [];
      await learnIdentity();
      try {
        for (const s of steps) await step(s, seen);
      } catch (error) {
        // Windows fails some set-ups the other systems pass; the message names this folder.
        if (error instanceof Error) error.message = mask(error.message);
        throw error;
      }
      return seen;
    },
    async end(): Promise<void> {
      for (const r of results) if (r.acquired) await r.release();
      live.kill("SIGKILL");
      rmSync(root, { recursive: true, force: true });
    },
  };
}

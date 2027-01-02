// The original `AutoUpdater` on a scripted install: a fake command runner answers, the files are
// real, and every command, notice and file left is kept.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { AutoUpdater } from "../../../../src/core/auto-updater.js";
import { ChannelActivityRegistry } from "../../../../src/core/channel-activity-registry.js";

export const NOW = 1_790_000_000_000;
const signal = process.kill.bind(process);
// Probes (signal 0) stay real; nothing is ever really signalled.
process.kill = ((pid: number, sig?: string | number) => (sig === 0 ? signal(pid, 0) : true)) as typeof process.kill;

export type Answer = { match: string; ok?: string; err?: string; write?: Record<string, string> };
export interface Scenario {
  layout: "git" | "global" | "local";
  files: Record<string, string>;
  answers: Answer[];
  /** The command (counted from 1) that fails, whatever it is. */
  failAt?: number;
  config: Record<string, unknown>;
  env?: Record<string, string>;
  health?: string;
  daemon?: boolean;
  busy?: boolean;
  runtimes?: { pid: number; command: string; cwd: string | null; sameInstallRoot: boolean }[];
  ops: string[];
}

export const installOf = (layout: string) =>
  layout === "git" ? "inst" : layout === "global" ? "g/lib/node_modules/strada-brain" : "owner/node_modules/strada-brain";

function mask(text: string, root: string): string {
  const rel = (at: number) => `T${Math.round((at - NOW) / 1000)}`;
  // The folder as JSON text escapes it, once and twice over.
  const inJson = (value: string) => JSON.stringify(value).slice(1, -1);
  return text
    .split(inJson(inJson(root))).join("$S")
    .split(inJson(root)).join("$S")
    .split(root).join("$S")
    .replace(/"startTime":\s*[\d.]+/g, '"startTime":"S"')
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (iso) => rel(Date.parse(iso)))
    .replace(/(?<!\d)1\d{12}(?!\d)/g, (n) => rel(Number(n)))
    .replace(/"pid":\s*\d+/g, '"pid":"P"')
    // Linux only, so the key is left out here; `edges.json` holds whole lock bodies.
    .replace(/"bootStart":\s*"[^"]*",/g, "")
    .replace(/"token":\s*"[^"]*"/g, '"token":"K"');
}

function walk(dir: string, base: string, out: Record<string, string>): void {
  for (const name of fs.readdirSync(dir).sort()) {
    const full = path.join(dir, name);
    const rel = base ? `${base}/${name}` : name;
    if (fs.statSync(full).isDirectory()) walk(full, rel, out);
    else out[rel] = fs.readFileSync(full, "utf-8");
  }
}

/** The state folders are keyed by a hash of the (temporary) install root. */
const keyed = (rel: string) => rel.replace(/[0-9a-f]{16,}/g, "H").replace(/\.\d+\.tmp$/, ".P.tmp");

/** Runs the scenario; in `earlier` when an earlier run left a root there, which is then kept. */
export async function run(s: Scenario, earlier?: string) {
  const root = earlier ?? fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "upd-")));
  const put = (files: Record<string, string>) => {
    for (const [rel, content] of Object.entries(files)) {
      const full = path.join(root, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content);
    }
  };
  if (earlier === undefined) put(s.files);
  const install = path.join(root, installOf(s.layout));
  fs.mkdirSync(path.join(root, "state"), { recursive: true });
  if (s.layout === "git") fs.mkdirSync(path.join(install, ".git"), { recursive: true });
  process.env["STRADA_AUTO_UPDATE_STASH"] = s.env?.["STRADA_AUTO_UPDATE_STASH"] ?? "";
  const calls: string[] = [];
  const locks: Record<string, string> = {};
  const answers = s.answers.map((a) => ({ ...a }));
  const registry = new ChannelActivityRegistry();
  if (s.busy) registry.recordActivity("cli", "chat");
  const updater = new AutoUpdater(
    { autoUpdate: s.config as never },
    registry,
    { hasRunningTasks: () => false },
    {
      installRoot: install,
      stateRoot: path.join(root, "state"),
      globalNpmRootResolver: () => (s.layout === "global" ? path.join(root, "g/lib/node_modules") : null),
      commandRunner: async (cmd, args, timeoutMs, cwd) => {
        const line = `${cmd} ${args.join(" ")}`;
        calls.push(mask(`${line} | ${timeoutMs} | ${cwd ?? "-"}`, root));
        const held: Record<string, string> = {};
        walk(root, "", held);
        for (const [rel, content] of Object.entries(held)) {
          if (rel.includes("update.lock")) locks[keyed(rel)] ??= mask(content, root);
        }
        if (calls.length === s.failAt) throw new Error(`${line} failed: exit 1\nboom at call ${calls.length}`);
        const found = answers.findIndex((a) => line.includes(a.match));
        if (found < 0) return "";
        const answer = answers[found]!;
        // Every answer but the last of its kind is used once.
        if (answers.some((a, i) => i > found && a.match === answer.match)) answers.splice(found, 1);
        if (answer.write) put(answer.write);
        if (answer.err !== undefined) throw new Error(answer.err);
        return answer.ok ?? "";
      },
      sourceLauncherRefresher: async () => void calls.push("<refresh launchers>"),
      isDaemonProcess: () => s.daemon === true,
      healthChecker: async () => {
        calls.push("<health check>");
        if (s.health !== undefined) throw new Error(s.health);
      },
      runtimeInspector: async () => s.runtimes ?? [],
    },
  );
  const notices: string[] = [];
  updater.setNotifyFn((msg) => notices.push(mask(msg, root)));
  const results: unknown[] = [];
  for (const op of s.ops) {
    try {
      const value =
        op === "check"
          ? await updater.checkForUpdate()
          : op === "update"
            ? await updater.performUpdate()
            : op === "tick"
              ? await updater.requestImmediateCheck()
              : await updater.getPostUpdateNotice();
      results.push(mask(JSON.stringify(value ?? null), root));
    } catch (error) {
      results.push({ threw: mask(String((error as Error).message), root) });
    }
  }
  updater.shutdown();
  const left: Record<string, string> = {};
  walk(root, "", left);
  const files: Record<string, string> = {};
  for (const [rel, content] of Object.entries(left)) files[keyed(rel)] = mask(content, root);
  if (earlier === undefined) fs.rmSync(root, { recursive: true, force: true });
  return { calls, results, notices, locks, files };
}


// What surrounds the updater, recorded from the original: the daemon over a scripted `fork`
// under a clock of our own, the launcher's menu and prompt, boot reports over a dependency scan
// and a connected bridge, and the sentences and versions of updates.
import { EventEmitter } from "node:events";
import * as childProcess from "node:child_process";
import * as fs from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { loadConfig, resetConfigCache } from "../../../../src/config/config.js";
import { AutoUpdater } from "../../../../src/core/auto-updater.js";
import { buildBootReport, summarizeBootReport, summarizeCapabilityHealth, supervisorDeathMarkerPath } from "../../../../src/core/boot-report.js";
import { buildLauncherMenu, getConfiguredDefaultChannel, promptLauncherAction, resolveQuickLaunchAction } from "../../../../src/core/launcher.js";
import { describeAgo, describeRollback, describeSpan, describeUpdateEvent, describeUpdateHold, describeWhen } from "../../../../src/core/update-history.js";
import { Daemon } from "../../../../src/gateway/daemon.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson } from "../W10-SET1/windows.js";

const record = recorder("sb-app/around");
const rand = random(Number(process.env.SB_SEED ?? 20261228));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const tmp = () => fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "around-")));
const require = createRequire(import.meta.url);
const NOW = 1_790_000_000_000;

// The clock: timers run when the case advances it.
const real = { setTimeout, clearTimeout, now: Date.now };
let clock = 0;
let sequence = 0;
let timers: { id: number; due: number; run: () => void }[] = [];
const flush = async (): Promise<void> => {
  for (let i = 0; i < 4; i += 1) await new Promise((done) => setImmediate(done));
};
async function advance(ms: number): Promise<void> {
  const end = clock + ms;
  await flush();
  for (;;) {
    const next = timers.filter((t) => t.due <= end).sort((a, b) => a.due - b.due || a.id - b.id)[0];
    if (!next) break;
    clock = next.due;
    timers = timers.filter((t) => t !== next);
    next.run();
    await flush();
  }
  clock = end;
}
function fakeTime(on: boolean): void {
  timers = [];
  clock = 0;
  if (!on) {
    Object.assign(globalThis, { setTimeout: real.setTimeout, clearTimeout: real.clearTimeout });
    Date.now = real.now;
    return;
  }
  Object.assign(globalThis, {
    setTimeout: (run: () => void, ms: number) => {
      const id = (sequence += 1);
      timers.push({ id, due: clock + (ms >= 1 && ms <= 2 ** 31 - 1 ? Math.trunc(ms) : 1), run });
      return { id, unref() {} };
    },
    clearTimeout: (handle?: { id: number }) => void (timers = timers.filter((t) => t.id !== handle?.id)),
  });
  Date.now = () => NOW + clock;
}

// The daemon.
type Op =
  | ["start"] | ["stop"] | ["advance", number] | ["signal", "SIGTERM" | "SIGINT"]
  | ["exit", number, number | null, string | null] | ["error", number, string] | ["connected", number, boolean] | ["sent", number, boolean];
interface Timeline { options: Record<string, unknown>; ops: Op[] }

async function timeline(t: Timeline) {
  const events: string[] = [];
  const say = (line: string) => void events.push(`${clock} ${line}`);
  const children: (EventEmitter & { connected: boolean; sent?: (error: Error | null) => void })[] = [];
  const cp = require("node:child_process") as { fork: typeof childProcess.fork };
  const fork = cp.fork;
  const on = process.on;
  const exit = process.exit;
  const handlers: Record<string, (() => void)[]> = { SIGINT: [], SIGTERM: [] };
  cp.fork = ((entry: string, args: string[], options: { env: Record<string, string>; stdio: string }) => {
    const nth = children.length;
    say(`fork ${nth} ${entry} ${JSON.stringify(args)} ${options.env["STRADA_DAEMON"]}`);
    const child = Object.assign(new EventEmitter(), {
      connected: true,
      pid: 100 + nth,
      kill: (signal: string) => say(`kill ${nth} ${signal}`),
      send: (message: unknown, done: (error: Error | null) => void) => {
        say(`send ${nth} ${JSON.stringify(message)}`);
        children[nth]!.sent = done;
      },
    });
    children.push(child);
    return child;
  }) as never;
  syncBuiltinESMExports();
  process.on = ((name: string, handler: () => void) => {
    handlers[name]!.push(handler);
    return process;
  }) as never;
  process.exit = ((code: number) => say(`leave ${code}`)) as never;
  delete process.env["TELEGRAM_BOT_TOKEN"];
  process.env["LOG_FILE"] = "the-log";
  const marker = supervisorDeathMarkerPath();
  fs.rmSync(marker, { force: true });
  fakeTime(true);
  const last = getLogRingBuffer().at(-1);
  try {
    const daemon = new Daemon({ entryPoint: "/i/index.js", ...t.options });
    for (const op of t.ops) {
      if (op[0] === "start") await daemon.start();
      else if (op[0] === "stop") void daemon.stop().then(() => say("stopped"));
      else if (op[0] === "advance") await advance(op[1]);
      else if (op[0] === "signal") handlers[op[1]]!.forEach((h) => h());
      else {
        const child = children[op[1]];
        if (op[0] === "exit") child?.emit("exit", op[2], op[3]);
        else if (op[0] === "error") child?.emit("error", new Error(op[2]));
        else if (op[0] === "connected") child && (child.connected = op[2]);
        else child?.sent?.(op[2] ? null : new Error("closed"));
      }
      await flush();
      say(`${op.join(" ")}: ${daemon.isRunning() ? "running" : "not running"}`);
    }
    await flush();
    const buffer = getLogRingBuffer();
    const dated = (text: string) => text.replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "AT");
    const logs = buffer.slice(last ? buffer.lastIndexOf(last) + 1 : 0).map((e) => dated(`${e.level} ${e.message} ${JSON.stringify(e.meta ?? null)}`));
    const written = fs.existsSync(marker) ? dated(fs.readFileSync(marker, "utf-8")) : null;
    const exitCode = process.exitCode ?? 0;
    return { events, logs, marker: written, exitCode, listening: Object.values(handlers).map((h) => h.length) };
  } finally {
    fakeTime(false);
    process.exitCode = 0;
    fs.rmSync(marker, { force: true });
    cp.fork = fork;
    syncBuiltinESMExports();
    process.on = on;
    process.exit = exit;
  }
}
process.env["STRADA_HOME"] = tmp();
createLogger("info", path.join(tmp(), "log.txt"));
const day = (name: string, options: Record<string, unknown>, ops: Op[]) =>
  record.caseAsync(`daemon ${name}`, "timeline", { options, ops }, () => timeline({ options, ops }));
await day("stopped before it started", {}, [["stop"]]);
await day("stops in time", {}, [["start"], ["stop"], ["advance", 9_999], ["exit", 0, 0, null], ["advance", 60_000]]);
await day("is killed after ten seconds", {}, [["start"], ["stop"], ["advance", 10_000], ["exit", 0, null, "SIGKILL"], ["advance", 60_000]]);
await day("stopped twice", {}, [["start"], ["stop"], ["advance", 4_000], ["stop"], ["advance", 6_000], ["exit", 0, 0, null], ["advance", 60_000]]);
await day("stopped twice, never exits", {}, [["start"], ["stop"], ["advance", 4_000], ["stop"], ["advance", 60_000]]);
await day("started again while it stops", {}, [["start"], ["stop"], ["advance", 100], ["start"], ["exit", 0, 0, null], ["advance", 60_000], ["stop"], ["exit", 1, 0, null]]);
await day("started again while it stops, the old child stays", {}, [["start"], ["stop"], ["advance", 100], ["start"], ["advance", 60_000], ["exit", 0, 0, null], ["advance", 5_000]]);
await day("started twice", {}, [["start"], ["start"], ["exit", 0, 1, null], ["advance", 2_000], ["stop"], ["exit", 1, 0, null], ["exit", 2, 0, null], ["advance", 20_000]]);
await day("stopped while it waits to restart", {}, [["start"], ["exit", 0, 1, null], ["advance", 500], ["stop"], ["advance", 5_000]]);
await day("a signal", {}, [["start"], ["signal", "SIGTERM"], ["advance", 10], ["exit", 0, 0, null]]);
await day("two signals", {}, [["start"], ["signal", "SIGINT"], ["signal", "SIGTERM"], ["exit", 0, 0, null]]);
await day("a signal while it waits to restart", {}, [["start"], ["exit", 0, 1, null], ["signal", "SIGINT"], ["advance", 5_000]]);
await day("a signal to a child that stays", {}, [["start"], ["signal", "SIGINT"], ["advance", 10_000]]);
await day("windows", { platform: "win32" }, [["start"], ["stop"], ["sent", 0, true], ["advance", 10_000], ["exit", 0, null, "SIGKILL"]]);
await day("windows, the message is lost", { platform: "win32" }, [["start"], ["stop"], ["sent", 0, false], ["exit", 0, null, "SIGTERM"]]);
await day("windows, lost once it is gone", { platform: "win32" }, [["start"], ["stop"], ["exit", 0, 0, null], ["sent", 0, false]]);
await day("windows, no channel", { platform: "win32" }, [["start"], ["connected", 0, false], ["stop"], ["exit", 0, 1, null]]);
await day("cannot start", {}, [["start"], ["error", 0, "spawn node ENOENT"], ["advance", 60_000], ["stop"], ["advance", 10_000]]);
await day("runs long enough", { baseDelay: 10 }, [["start"], ["exit", 0, 1, null], ["advance", 10], ["exit", 1, 1, null], ["advance", 300_020], ["exit", 2, 1, null], ["advance", 10]]);
await day("runs almost long enough", { baseDelay: 10 }, [["start"], ["exit", 0, 1, null], ["advance", 10], ["advance", 299_999], ["exit", 1, 1, null], ["advance", 20], ["advance", 299_998], ["exit", 2, 0, null], ["advance", 100]]);
await day("odd delays", { baseDelay: 0.4, maxDelay: 1.7, maxRestarts: 3.5 }, [["start"], ["exit", 0, 1, null], ["advance", 5], ["exit", 1, 1, null], ["advance", 5], ["exit", 2, 1, null], ["advance", 5], ["exit", 3, 1, null], ["advance", 5], ["exit", 4, 1, null], ["advance", 5]]);
await day("a negative limit", { maxRestarts: -1 }, [["start"], ["exit", 0, null, "SIGSEGV"], ["advance", 5], ["start"], ["stop"]]);
for (let i = 0; i < 60; i += 1) {
  const options = { maxRestarts: pick([0, 1, 2, 10]), baseDelay: pick([5, 1000]), maxDelay: pick([8, 3000]), ...(rand() < 0.3 ? { platform: "win32" } : {}), ...(rand() < 0.2 ? { args: ["supervise", "--é"] } : {}) };
  const ops: Op[] = [["start"]];
  const length = 3 + Math.floor(rand() * 9);
  // A child exits once.
  const gone = new Set<number>();
  for (let j = 0; j < length; j += 1) {
    const child = pick([0, 0, 1, 1, 2, 3]);
    const op = pick<Op>([["start"], ["stop"], ["advance", pick([1, 5, 1000, 9_000, 10_000, 300_000])], ["advance", 4000], ["signal", pick(["SIGTERM", "SIGINT"])],
      ["exit", child, pick([0, 1, 137]), null], ["exit", child, null, pick(["SIGKILL", "SIGTERM"])], ["exit", child, 1, null], ["error", child, "é"], ["connected", child, false], ["sent", child, pick([true, false])]]);
    if (op[0] === "exit") {
      if (gone.has(child)) continue;
      gone.add(child);
    }
    ops.push(op);
  }
  await day(`random ${i}`, options, ops);
}

// The launcher.
const specs = ["web", "cli", "telegram", "web,telegram", "telegram,cli", "cli,web", "slack, teams", "discord,discord", "", "nothing", "WEB", "web,nothing", ",", "whatsapp,irc,matrix", " web "];
for (const spec of [...specs, "ＷＥＢ", "TELEGRAM , Web", "\u00a0cli\ufeff", "İ", "web;cli"]) {
  record.case(`default ${JSON.stringify(spec)}`, "default", spec, () => getConfiguredDefaultChannel({ DEFAULT_CHANNEL: spec }));
}
record.case("no default", "default", null, () => getConfiguredDefaultChannel({}));
const flags = ["web", "terminal", "cli", "telegram", "discord", "slack", "teams", "daemon"];
for (let bits = 0; bits < 256; bits += 1) {
  const options = Object.fromEntries(flags.filter((_, i) => bits & (1 << i)).map((f) => [f, true]));
  record.case(`quick ${Object.keys(options).join(" ")}`, "quick", options, () => resolveQuickLaunchAction(options));
}
const ports = [[3000, 3100], [0, 65535], [80.5, 1e21]];
specs.forEach((defaultChannel, i) => {
  const [webPort, dashboardPort] = ports[i % 3] as [number, number];
  const context = { defaultChannel, webPort, dashboardPort };
  record.case(`menu ${JSON.stringify(defaultChannel)}`, "menu", context, () => buildLauncherMenu(context));
});
const talks: (string | { code?: string; message: string })[][] = [
  [""], ["  2\t"], ["9", "x", "3"], ["0", "01", "1.0"], ["\u00a04\ufeff"], ["6"], ["5"], ["１"], ["", "2"],
  [{ code: "ABORT_ERR", message: "Aborted with Ctrl+C" }], ["7", { code: "ABORT_ERR", message: "x" }], [{ code: "ERR_USE_AFTER_CLOSE", message: "readline was closed" }], ["8", { message: "broken é" }],
];
const lines = require("node:readline/promises") as { createInterface: unknown };
for (const defaultChannel of ["web", "cli", "telegram", "web,cli"]) {
  for (const [i, talk] of talks.entries()) {
    const context = { defaultChannel, webPort: 3000, dashboardPort: 3100 };
    await record.caseAsync(`prompt ${defaultChannel} ${i}`, "prompt", { context, talk }, async () => {
      const said: string[] = [];
      const answers = [...talk];
      const make = lines.createInterface;
      const log = console.log;
      lines.createInterface = () => ({
        question: async (prompt: string) => {
          said.push(`? ${prompt}`);
          // A talk that runs out takes the default.
          const answer = answers.shift() ?? "";
          if (typeof answer === "string") return answer;
          throw Object.assign(new Error(answer.message), { code: answer.code });
        },
        close: () => said.push("closed"),
      });
      syncBuiltinESMExports();
      console.log = (line: string) => void said.push(line);
      try {
        const action = await promptLauncherAction(context).catch((error: Error) => ({ threw: error.message }));
        return { said, action };
      } finally {
        console.log = log;
        lines.createInterface = make;
        syncBuiltinESMExports();
      }
    });
  }
}

// Boot reports.
const key = "sk-" + "ant-api03-invented";
const checkouts = [undefined, null, { path: "/x/Strada.Modules", source: "configured-path", version: "1.0.0", commit: "abc1234" }, { path: "/y/é", source: "sibling-checkout", version: null, commit: null }];
const markers = [undefined, "null", "3", '"text"', "[]", "true", '{"lastExit":null}', '{"lastExit":{"code":null,"signal":""},"restarts":null,"maxRestarts":null,"at":null}', '{"lastExit":{"code":0},"restarts":"2","maxRestarts":"x","at":""}',
  '{"lastExit":{"signal":"SIGÉ","code":4},"restarts":-1,"maxRestarts":0,"at":5}', '{"lastExit":"text","restarts":1.5}', '{"lastExit":[1],"at":[1,[2,null]],"maxRestarts":{}}', '{"lastExit":{"signal":["a","b"]},"restarts":true}', '{"lastExit":{"code":false},"restarts":[4]}', '\ufeff{}', "", "{}x"];
for (let i = 0; i < 60; i += 1) {
  const envs: Record<string, string> = {};
  const maybe = (name: string, values: string[]) => {
    const value = pick([undefined, ...values]);
    if (value !== undefined) envs[name] = value;
  };
  for (const name of ["RAG_ENABLED", "STREAMING_ENABLED", "MULTI_AGENT_ENABLED", "SUPERVISOR_ENABLED", "TASK_DELEGATION_ENABLED", "VAULT_ENABLED", "MEMORY_ENABLED", "STRADA_DAEMON_ENABLED", "DASHBOARD_ENABLED", "DEPLOY_ENABLED", "READ_ONLY_MODE"]) maybe(name, ["true", "false"]);
  const bridge = {
    installed: pick([true, true, false]), sourcePath: pick([null, "/m", ""]), version: pick([null, "1.2.0", ""]), toolCount: pick([0, 1, 40]), resourceCount: pick([0, 1, 2]), promptCount: pick([0, 1, 5]),
    bridgeConfigured: pick([true, false]), bridgeConnected: pick([true, true, false]), bridgeState: pick(["connected", "reconnecting", ""]), availableToolCount: pick([0, 1, 2]), unavailableToolCount: pick([0, 1, 7]),
    ...pick([{}, { activeEditorPort: null }, { activeEditorPort: 7777 }, { activeEditorPort: 0 }]), ...pick([{}, { activeEditorInstanceId: "inst-1" }, { activeEditorInstanceId: "" }]),
    ...pick([{}, { activeEditorProjectName: "Game é" }, { activeEditorProjectName: "" }]), ...pick([{}, { editorSelectionSource: "auto" }, { editorSelectionSource: null }]), ...pick([{}, { editorDiscoveryCount: 0 }, { editorDiscoveryCount: 1 }, { editorDiscoveryCount: 3 }]),
    ...pick([{}, { bridgeUnavailableReason: "no editor" }, { bridgeUnavailableReason: "" }]), ...pick([{}, { lastError: "refused" }, { lastError: "" }]), ...pick([{}, { installSource: "global-install" }, { installSource: null }]), ...pick([{}, { refusedCopy: null }, { refusedCopy: { path: "/r", reason: "old" } }]),
  };
  const deps = { modulesInstalled: pick([true, false, false]), modulesPath: pick([null, "/p/m", ""]), ...pick([{}, { modulesVersion: null }, { modulesVersion: "2.0.0" }, { modulesVersion: "" }]),
    ...pick([{}, { modulesIncomplete: null }, { modulesIncomplete: "an empty folder at /p" }, { modulesIncomplete: "" }]), ...pick([{}, { modulesUnreferenced: null }, { modulesUnreferenced: "at /q, not in the manifest" }]), modulesCheckout: pick(checkouts) };
  const options = {
    channelType: pick(["web", "cli", "telegram", "web,telegram", "slack,discord", "nothing", " WEB "]),
    channelHealthy: pick([undefined, true, false]), daemonMode: pick([undefined, true, false]), providerHealthy: pick([undefined, true, false]),
    embeddingStatus: pick([undefined, { state: "disabled", verified: false, usingHashFallback: false }, { state: "disabled", notice: "off", verified: false, usingHashFallback: true }, { state: "active", notice: "", verified: true, usingHashFallback: true }, { state: "degraded", notice: "", verified: false, usingHashFallback: false }]),
    deploymentWired: pick([undefined, true, false]), alertingWired: pick([undefined, true, false]), backupWired: pick([undefined, true, false]),
    primaryProviderSupportsStreaming: pick([undefined, true, false]), supervisorWired: pick([undefined, true, false, "not-measured"]), multiAgentWired: pick([undefined, true, false]), delegationWired: pick([undefined, true, false]),
    vaultRetrieval: pick([undefined, { registered: 1, semantic: false }, { registered: 3, semantic: true, pending: true }, { registered: 2, semantic: false, pending: false }]),
    stradaMcpRuntime: pick([undefined, bridge, bridge, bridge]), stradaMcpLoadFailure: pick([undefined, null, { refused: true, detail: "" }, { refused: false, detail: "boom é" }]),
    stradaDeps: pick([undefined, deps, deps, deps]), startupNotices: pick([undefined, [], ["one"]]),
  };
  const marker = i < markers.length ? markers[i] : pick(markers);
  const pentest = pick([0, 4, 5]);
  const install = pick([undefined, "{", '{"dependencies":null}', '{"dependencies":{"nodemailer":""}}', '{"devDependencies":{"nodemailer":"1"}}', '{"optionalDependencies":{"nodemailer":"1"},"dependencies":[]}', "null"]);
  await record.caseAsync(`report ${i}`, "report", { envs, options, marker, pentest, install }, async () => {
    const root = tmp();
    const put = (rel: string, text: string) => {
      fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
      fs.writeFileSync(path.join(root, rel), text);
    };
    fs.mkdirSync(path.join(root, "unity", "Assets"), { recursive: true });
    fs.mkdirSync(path.join(root, "install"), { recursive: true });
    if (install !== undefined) put("install/package.json", install);
    ["run-all-tests", "test-sast", "test-path-traversal", "test-command-injection", "test-ssrf"].slice(0, pentest).forEach((n) => put(`install/pentest/scripts/${n}.sh`, ""));
    const markerPath = supervisorDeathMarkerPath();
    fs.rmSync(markerPath, { force: true });
    if (marker !== undefined) {
      fs.mkdirSync(path.dirname(markerPath), { recursive: true });
      fs.writeFileSync(markerPath, marker);
    }
    resetConfigCache();
    const env = { STRADA_HOME: process.env["STRADA_HOME"]!, ANTHROPIC_API_KEY: key, UNITY_PROJECT_PATH: path.join(root, "unity"), ...envs };
    const report = buildBootReport({ ...options, config: loadConfig(env), installRoot: path.join(root, "install") } as never);
    return {
      report: JSON.stringify({ ...report, generatedAt: "AT" }).split(inJson(root)).join("$S"),
      markerLeft: fs.existsSync(markerPath), summary: summarizeBootReport(report), health: summarizeCapabilityHealth(report.capabilities),
    };
  });
}

// Versions and sentences.
const versions = ["1.2.3", "1.10.0", "2", "", "1.2.3-beta.1", " 1.2.3 ", "0x1.2.3", "1e1.0.0", "1..3", "1.2.3.4", "1.-1.0", "Infinity.0.0"];
for (const current of versions) for (const remote of versions) record.case(`newer ${current} ${remote}`, "newer", [current, remote], () => AutoUpdater.isNewerVersion(current, remote));
["1.2.3\n", "\ufeff 1.2.3 x", "1.2", "npm 1.2.3", "1.2.3-beta\u00a0x", "1.2.3\u0085x", "1.2.3garbage more", "", "01.002.0003", "1.2.3\u2028x", "[\n'1.2.3'\n]", "١.٢.٣"].forEach((output) =>
  record.case(`version ${JSON.stringify(output)}`, "version", output, () => AutoUpdater.parseVersionFromOutput(output)));
const spans = [0, 1, 499, 500, 1499, 1500, 29_500, 59_499, 59_500, 89_999, 90_000, 3_569_999, 3_570_000, 3_600_000, 3_629_999, 3_630_000, 86_369_999, 86_370_000, 86_400_000, 90_000_000, 1e12, 1e25, -1, -499, -500, -501, -60_000, -1e9, 0.5];
for (const ms of spans) record.case(`span ${ms}`, "span", ms, () => [describeSpan(ms), describeAgo(ms), describeWhen(NOW + ms, NOW)]);
["rolled-back", "refused", "incomplete", "none", ""].forEach((o) => record.case(`rollback ${o}`, "rollback", o, () => describeRollback(o as never)));
const long = "x".repeat(159) + "😀tail";
const holds = [
  { target: "abcdefghijk", step: "build", cause: "a\nb", at: NOW - 1, failures: 1, retryAfter: NOW + 1 }, { target: "1.2.3", step: "", cause: "", at: NOW + 5000, failures: 0, retryAfter: NOW, rollback: "none" },
  { target: "1234567😀x", step: "é", cause: long, at: NOW - 1e8, failures: 7, retryAfter: NOW + 1e9, rollback: "refused" }, { target: "a", step: "s", cause: "\r\nx", failures: "1", retryAfter: NOW + 1, rollback: "rolled-back" },
  { target: "a", step: null, cause: "c", at: null, failures: null, retryAfter: NOW + 1, rollback: "unheard of" }, { target: "a", cause: "c", at: "x", failures: [1, 2], retryAfter: NOW - 1, rollback: "" }, { target: "a", retryAfter: 1 }, { target: "a", cause: null, retryAfter: 1 }, { target: "a", cause: 4, retryAfter: 1 },
  { target: "a", cause: "c", step: { a: 1 }, at: [NOW - 5000], failures: true, retryAfter: NOW + 1e5, rollback: null }, { target: "a", cause: "c", step: 1e21, at: true, failures: 1.5, retryAfter: 1e300, rollback: "incomplete" },
];
holds.forEach((hold, i) => record.case(`hold ${i}`, "hold", hold, () => describeUpdateHold(hold as never, NOW)));
const events = [undefined, { at: NOW - 60_000, kind: "pulled", from: "aaaaaaaaaaaa", to: "bbbbbbbbbbbb" }, { at: NOW, kind: "failed", from: "a", reason: "why" }, { at: NOW + 1e6, kind: "odd é", from: "a", to: "", reason: "" }, { at: -1e14, kind: "", from: "1234567😀", to: "b", reason: "a\nb" },
  { at: NOW, kind: "k", from: 5, to: "b" }, { at: NOW, kind: "k", from: "b", to: 5 }, { at: NOW, kind: "k", from: [1, 2], to: "b" }, { at: NOW, kind: "k", reason: { a: 1 } }, { at: NOW, kind: "k", reason: [1, null, "x"] }, { at: 1e999, kind: "k" }];
events.forEach((event, i) => record.case(`event ${i}`, "event", event ?? null, () => describeUpdateEvent(event as never, NOW)));

record.write();
process.exit(0);

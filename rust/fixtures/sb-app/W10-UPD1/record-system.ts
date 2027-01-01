// The process-list readers, the supervisor's death marker and Telegram notice, a real crash loop
// under the daemon, and boot reports, recorded from the original.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { AutoUpdater } from "../../../../src/core/auto-updater.js";
import { buildBootReport, supervisorDeathMarkerPath } from "../../../../src/core/boot-report.js";
import { loadConfig, resetConfigCache } from "../../../../src/config/config.js";
import { Daemon } from "../../../../src/gateway/daemon.js";
import {
  announceSupervisorDeath,
  describeSupervisorDeath,
  telegramChatIdsFromEnv,
} from "../../../../src/gateway/supervisor-death.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson } from "../W10-SET1/windows.js";

const record = recorder("sb-app/system");
// Which signals there are, and their names, are the system's own: those cases are Linux's.
const signals = recorder("sb-app/signals");
const rand = random(Number(process.env.SB_SEED ?? 20261227));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const tmp = () => fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sys-")));
createLogger("error", path.join(tmp(), "log.txt"));
const Readers = AutoUpdater as unknown as Record<string, (text: string) => unknown>;

// Process listings as each system prints them.
const linux = `    1 /sbin/init splash
  812 node /home/a/strada/dist/index.js start --channel web
  813 /usr/bin/node --import tsx src/index.ts cli
  900 node dist/index.js supervise
  901 node dist/index.js --version
  902 node dist/index.js starting
  x12 node dist/index.js start
 4242   node   /opt/x/dist\\index.js   start   \n\n`;
const darwin = `  501 /usr/local/bin/node /Users/a/Library/Mobile Documents/strada/dist/index.js start
  502 /Applications/Node.app/Contents/MacOS/node src//index.ts supervise --x
  503 login -pf a`;
const windows = JSON.stringify([
  { pid: 7, command: '"C:\\\\Program Files\\\\nodejs\\\\node.exe" C:\\\\s\\\\dist\\\\index.js start' },
  { pid: "8", command: "  node src\\\\index.ts cli  " },
  { pid: "nope", command: "node dist/index.js start" },
  { pid: 9, command: null },
  { pid: 10 },
  { pid: 11, command: "notepad.exe" },
]);
const lsof = "p812\nfcwd\nn/home/a/strada\n";
const listings: [string, string][] = [
  ["parsePsRuntimeProcesses", linux],
  ["parsePsRuntimeProcesses", darwin],
  ["parsePsRuntimeProcesses", linux.replace(/\n/g, "\r\n")],
  ["parsePsRuntimeProcesses", ""],
  ["parseWindowsRuntimeProcesses", windows],
  ["parseWindowsRuntimeProcesses", JSON.stringify({ pid: 3, command: "node dist/index.js start" })],
  ["parseWindowsRuntimeProcesses", ""],
  ["parseWindowsRuntimeProcesses", "  "],
  ["parseWindowsRuntimeProcesses", "null"],
  ["parseWindowsRuntimeProcesses", "5"],
  ["parseWindowsRuntimeProcesses", "[null]"],
  ["parseWindowsRuntimeProcesses", "not json"],
  ["parseLsofCwd", lsof],
  ["parseLsofCwd", "p1\r\nn  \r\nn /x y \r\n"],
  ["parseLsofCwd", "p1\n"],
];
listings.forEach(([op, text], i) => record.case(`listing ${i}`, op, text, () => Readers[op]!(text)));

// The death notice.
const ids = ["1,2, 3", "  ", "-4 5\n6", "a,1b,7", "", ",,8,,", "٣"];
const tokens = [undefined, "", "  ", " tok ", "t"];
ids.forEach((list, i) => tokens.forEach((token, j) => {
  const env: Record<string, string> = { ALLOWED_TELEGRAM_USER_IDS: list };
  if (token !== undefined) env["TELEGRAM_BOT_TOKEN"] = token;
  record.case(`ids ${i} ${j}`, "ids", env, () => telegramChatIdsFromEnv(env) ?? null);
}));
for (let i = 0; i < 30; i += 1) {
  const report = {
    at: new Date(1_790_000_000_000 + Math.floor(rand() * 1e9)).toISOString(),
    restarts: Math.floor(rand() * 12),
    maxRestarts: pick([0, 3, 10, 2.5]),
    lastExit: { code: pick([null, 0, 1, 137]), signal: pick([null, "SIGKILL", "SIGSEGV", ""]) },
    entryPoint: pick(["/i/dist/index.js", "C:\\s\\dist\\index.js", 'a "b" é']),
    logHint: pick(["the daemon log (LOG_FILE)", "/var/log/s.log", ""]),
  };
  const chats = pick([[], ["1"], ["1", "-2", "3"]]);
  const statuses = pick([[200], [500, 200], [0, 200, 204]]);
  await record.caseAsync(`announce ${i}`, "announce", { report, chats, statuses }, async () => {
    const root = tmp();
    const markerPath = path.join(root, "a", "b", "marker.json");
    const requests: string[] = [];
    const outcome = await announceSupervisorDeath(report as never, {
      markerPath,
      telegram: chats.length > 0 ? { token: "tok", chatIds: chats } : undefined,
      fetchImpl: (async (url: string, init: { body: string }) => {
        const status = statuses[requests.length % statuses.length]!;
        requests.push(`${url} ${init.body}`);
        if (status === 0) throw new Error("offline");
        return new Response(null, { status });
      }) as never,
    });
    return {
      outcome: [outcome.markerWritten, outcome.telegramAttempted, outcome.telegramDelivered],
      requests,
      marker: fs.readFileSync(markerPath, "utf-8"),
      folder: fs.readdirSync(path.dirname(markerPath)),
      text: describeSupervisorDeath(report as never),
    };
  });
}

// A child that keeps dying, under the real supervisor.
const crashers: Record<string, string> = {
  exit: "require('fs').appendFileSync(process.argv[2], `${process.argv[3]} ${process.env.STRADA_DAEMON}\\n`); process.exit(3);",
  killed: "require('fs').appendFileSync(process.argv[2], `${process.argv[3]} ${process.env.STRADA_DAEMON}\\n`); process.kill(process.pid, 'SIGKILL');",
};
// Every signal that can end a child, one Node has no name for among them.
for (const signal of ["SIGHUP", "SIGINT", "SIGQUIT", "SIGILL", "SIGTRAP", "SIGABRT", "SIGBUS", "SIGFPE", "SIGUSR2", "SIGALRM", "SIGTERM",
  "SIGSTKFLT", "SIGXCPU", "SIGVTALRM", "SIGPROF", "SIGIO", "SIGPWR", "SIGSYS", 40]) {
  crashers[`signal ${signal}`] = crashers["killed"]!.replace("'SIGKILL'", JSON.stringify(signal)) + " setInterval(() => {}, 1000);";
}
for (const [kind, script] of Object.entries(crashers)) {
  for (const maxRestarts of kind.startsWith("signal") ? [0] : [0, 2]) {
    const into = kind.startsWith("signal") ? signals : record;
    await into.caseAsync(`daemon ${kind} ${maxRestarts}`, "daemon", { script, maxRestarts }, async () => {
      const root = tmp();
      process.env["STRADA_HOME"] = path.join(root, "home");
      process.env["LOG_FILE"] = "the-log";
      delete process.env["TELEGRAM_BOT_TOKEN"];
      const entry = path.join(root, "child.cjs");
      fs.writeFileSync(entry, script);
      const runs = path.join(root, "runs");
      const daemon = new Daemon({ entryPoint: entry, args: [runs, "start"], maxRestarts, baseDelay: 5, maxDelay: 8 });
      // A source checkout keeps the marker under the repository, whatever STRADA_HOME says.
      const marker = supervisorDeathMarkerPath();
      fs.rmSync(marker, { force: true });
      await daemon.start();
      while (!fs.existsSync(marker)) await new Promise((done) => setTimeout(done, 10));
      const exitCode = process.exitCode;
      process.exitCode = 0;
      const written = fs.readFileSync(marker, "utf-8");
      fs.rmSync(marker, { force: true });
      return {
        runs: fs.readFileSync(runs, "utf-8"),
        running: daemon.isRunning(),
        exitCode,
        marker: written.split(inJson(root)).join("$S").replace(/\d{4}-[\d-]+T[\d:.]+Z/, "AT"),
      };
    });
  }
}

// Boot reports over an invented install.
const key = "sk-" + "ant-api03-invented";
for (let i = 0; i < 90; i += 1) {
  const envs: Record<string, string> = {};
  const maybe = (name: string, values: string[]) => {
    const value = pick([undefined, ...values]);
    if (value !== undefined) envs[name] = value;
  };
  maybe("RAG_ENABLED", ["true", "false"]);
  maybe("STREAMING_ENABLED", ["true", "false"]);
  maybe("MULTI_AGENT_ENABLED", ["true", "false"]);
  maybe("SUPERVISOR_ENABLED", ["true", "false"]);
  maybe("TASK_DELEGATION_ENABLED", ["true", "false"]);
  maybe("SLACK_BOT_TOKEN", ["xoxb-invented"]);
  maybe("DISCORD_BOT_TOKEN", ["invented"]);
  maybe("WHATSAPP_SESSION_PATH", ["wa"]);
  maybe("STRADA_GOAL_MAX_DEPTH", ["3"]);
  maybe("DAEMON_DAILY_BUDGET", ["5"]);
  maybe("AUTO_UPDATE_ENABLED", ["false"]);
  maybe("VAULT_ENABLED", ["true", "false"]);
  const options = {
    channelType: pick(["web", "cli", "telegram", "web,telegram", "web,cli", "", "discord"]),
    channelHealthy: pick([undefined, true, false]),
    daemonMode: pick([undefined, true, false]),
    providerHealthy: pick([undefined, true, false]),
    embeddingStatus: pick([
      undefined,
      { state: "active", verified: true, usingHashFallback: false },
      { state: "active", verified: false, usingHashFallback: true },
      { state: "degraded", notice: "no embeddings", verified: false, usingHashFallback: false },
      { state: "degraded", verified: true, usingHashFallback: true },
    ]),
    deploymentWired: pick([true, false]),
    alertingWired: pick([true, false]),
    backupWired: pick([true, false]),
    primaryProviderSupportsStreaming: pick([undefined, true, false]),
    supervisorWired: pick([undefined, true, false, "not-measured"]),
    multiAgentWired: pick([undefined, true, false]),
    delegationWired: pick([undefined, true, false]),
    vaultRetrieval: pick([undefined, { registered: 0, semantic: false }, { registered: 2, semantic: true }, { registered: 1, semantic: false }, { registered: 0, semantic: true, pending: true }]),
    stradaMcpRuntime: pick([undefined, { installed: true, sourcePath: "/m", version: "1.2.0", toolCount: 3, resourceCount: 1, promptCount: 0, bridgeConfigured: true, bridgeConnected: false, bridgeState: "connecting", availableToolCount: 2, unavailableToolCount: 1, activeEditorPort: 7777, activeEditorProjectName: "Game", editorDiscoveryCount: 2, refusedCopy: { path: "/r", reason: "old" } },
      { installed: false, sourcePath: null, version: null, toolCount: 0, resourceCount: 0, promptCount: 0, bridgeConfigured: false, bridgeConnected: false, bridgeState: "none", availableToolCount: 0, unavailableToolCount: 0, bridgeUnavailableReason: "no editor", lastError: "x" }]),
    stradaMcpLoadFailure: pick([undefined, null, { refused: true, detail: "not trusted" }, { refused: false, detail: "boom" }]),
    startupNotices: pick([undefined, [], ["one", "two"]]),
  };
  const marker = pick([undefined, undefined, '{"at":"2026-01-01T00:00:00.000Z","restarts":3,"maxRestarts":3,"lastExit":{"code":1,"signal":null},"logHint":"l"}', "{", "{}"]);
  const scripts = pick([true, false]);
  const deps = pick([true, false]);
  await record.caseAsync(`boot ${i}`, "boot", { envs, options, marker, scripts, deps }, async () => {
    const root = tmp();
    fs.mkdirSync(path.join(root, "unity", "Assets"), { recursive: true });
    fs.mkdirSync(path.join(root, "home"), { recursive: true });
    fs.mkdirSync(path.join(root, "install"), { recursive: true });
    fs.writeFileSync(
      path.join(root, "install", "package.json"),
      JSON.stringify({
        ...(deps ? { dependencies: { nodemailer: "1" } } : {}),
        ...(scripts ? { scripts: { "test:pentest": "x", "test:security": "y" } } : {}),
      }),
    );
    const env = { STRADA_HOME: path.join(root, "home"), ANTHROPIC_API_KEY: key, UNITY_PROJECT_PATH: path.join(root, "unity"), ...envs };
    process.env["STRADA_HOME"] = env.STRADA_HOME;
    const markerPath = supervisorDeathMarkerPath();
    fs.rmSync(markerPath, { force: true });
    if (marker !== undefined) {
      fs.mkdirSync(path.dirname(markerPath), { recursive: true });
      fs.writeFileSync(markerPath, marker);
    }
    resetConfigCache();
    const report = buildBootReport({ ...options, config: loadConfig(env), installRoot: path.join(root, "install") } as never);
    return {
      report: JSON.stringify({ ...report, generatedAt: "AT" }).split(inJson(root)).join("$S"),
      markerLeft: fs.existsSync(markerPath),
    };
  });
}
record.write();
signals.write(path.join(path.dirname(process.env.SB_REPLAY_OUT!), "signals-linux.json"));
process.exit(0);

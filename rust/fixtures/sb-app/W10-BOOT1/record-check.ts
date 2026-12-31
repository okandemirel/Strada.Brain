// Records, on invented inputs: what the file-watch trigger reports about symbolic links (each step
// of a case ends with a file of its own, so that a reader knows when nothing more follows), how
// many turns the stages take to give things back, which projects a process table names, the
// memory statistics the dashboards show, and a roster that cannot learn of a refusal.
import { appendFileSync, mkdirSync, mkdtempSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { tmpdir } from "node:os";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { FileWatchTrigger } from "../../../../src/daemon/triggers/file-watch-trigger.js";
import { initializeProviderRuntimeStage } from "../../../../src/core/bootstrap-stages/stage-providers.js";
import { initializeOpsMonitoringStage } from "../../../../src/core/bootstrap-stages/stage-knowledge.js";
import { initializeMemory } from "../../../../src/core/bootstrap-memory.js";
import { detectActiveUnityProjectPaths } from "../../../../src/core/runtime-unity-project.js";
import { startModelSelection } from "../../../../src/core/model-selection-boot.js";
import { ModelRoster } from "../../../../src/agents/providers/selection/model-roster.js";
import { noteResponseFormatRefused, overlayModelShape, wasResponseFormatRefused } from "../../../../src/agents/providers/selection/model-shape.js";
import { AgentDBMemory } from "../../../../src/memory/unified/agentdb-memory.js";
import { AgentDBAdapter } from "../../../../src/memory/unified/agentdb-adapter.js";
import { FileMemoryManager } from "../../../../src/memory/file-memory-manager.js";
import { WebSocketDashboardServer } from "../../../../src/dashboard/websocket-server.js";
import { PrometheusMetrics } from "../../../../src/dashboard/prometheus.js";
import { loadConfig } from "../../../../src/config/config.js";
import { createLogger } from "../../../../src/utils/logger.js";

createLogger("error", join(tmpdir(), "record.log"));
const record = recorder("sb-app/boot1-check");
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

type Op = ["write" | "append" | "mkdir" | "rm", string] | ["link" | "rename", string, string];
interface Case { setup: Op[]; root?: string; recursive?: boolean; steps: Op[][] }

function run(base: string, [kind, a, b]: Op) {
  const path = join(base, a);
  if (kind === "mkdir") mkdirSync(path, { recursive: true });
  else if (kind === "rm") rmSync(path, { recursive: true });
  else if (kind === "append") appendFileSync(path, "more");
  else if (kind === "link") symlinkSync(path, join(base, b!));
  else if (kind === "rename") renameSync(path, join(base, b!));
  else {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, "x");
  }
}

const cases: Record<string, Case> = {
  "the root is a link to a folder": {
    setup: [["write", "real/old.cs"], ["link", "real", "root"]],
    steps: [[["write", "real/new.cs"]], [["append", "real/old.cs"]], [["write", "real/sub/deep.cs"]], [["rm", "real/old.cs"]]],
  },
  "a linked folder": {
    setup: [["write", "root/a.cs"], ["write", "real/old.cs"], ["write", "real/sub/deep.cs"], ["link", "real", "root/linked"]],
    steps: [[["write", "real/new.cs"]], [["append", "real/old.cs"], ["append", "real/sub/deep.cs"]], [["rm", "real/old.cs"]], [["rm", "root/linked"]], [["append", "real/new.cs"]]],
  },
  "a linked file": {
    setup: [["write", "root/a.cs"], ["write", "out/target.cs"], ["link", "out/target.cs", "root/linked.cs"]],
    steps: [[["append", "out/target.cs"]], [["write", "out/other.cs"]], [["rm", "root/linked.cs"]], [["append", "out/target.cs"]]],
  },
  "a linked file whose target goes": {
    setup: [["write", "root/a.cs"], ["write", "out/target.cs"], ["link", "out/target.cs", "root/linked.cs"]],
    steps: [[["rm", "out/target.cs"]], [["write", "out/target.cs"]], [["append", "out/target.cs"]]],
  },
  "a linked file whose target is replaced": {
    setup: [["write", "root/a.cs"], ["write", "out/target.cs"], ["link", "out/target.cs", "root/linked.cs"]],
    steps: [[["write", "out/fresh.cs"], ["rename", "out/fresh.cs", "out/target.cs"]], [["append", "out/target.cs"]]],
  },
  "links made while watching": {
    setup: [["write", "root/a.cs"], ["write", "out/target.cs"], ["write", "real/old.cs"]],
    steps: [[["link", "out/target.cs", "root/linked.cs"]], [["append", "out/target.cs"]], [["link", "real", "root/linked"]], [["append", "real/old.cs"], ["write", "real/new.cs"]]],
  },
  "a link made again": {
    setup: [["write", "root/a.cs"], ["write", "out/one.cs"], ["write", "out/two.cs"], ["link", "out/one.cs", "root/linked.cs"]],
    steps: [[["rm", "root/linked.cs"]], [["link", "out/two.cs", "root/linked.cs"]], [["append", "out/two.cs"]], [["append", "out/one.cs"]]],
  },
  "not recursive": {
    setup: [["write", "root/a.cs"], ["write", "root/sub/in.cs"], ["write", "out/target.cs"], ["write", "real/old.cs"], ["link", "out/target.cs", "root/linked.cs"], ["link", "real", "root/linked"]],
    recursive: false,
    steps: [[["append", "out/target.cs"]], [["append", "real/old.cs"], ["write", "real/new.cs"], ["append", "root/sub/in.cs"]], [["link", "real", "root/later"], ["mkdir", "root/other"]], [["write", "root/other/in.cs"], ["append", "real/old.cs"]]],
  },
  "one folder under three names": {
    setup: [["write", "root/a.cs"], ["write", "root/plain/old.cs"], ["link", "root/plain", "root/one"], ["link", "root/plain", "root/two"]],
    steps: [[["append", "root/plain/old.cs"]], [["write", "root/plain/new.cs"]], [["rm", "root/one"]], [["append", "root/plain/new.cs"]]],
  },
  "a broken link": {
    setup: [["write", "root/a.cs"], ["mkdir", "out"], ["link", "out/target.cs", "root/linked.cs"]],
    steps: [[["write", "out/target.cs"]], [["append", "out/target.cs"]], [["rm", "root/linked.cs"]], [["link", "out/target.cs", "root/linked.cs"]], [["append", "out/target.cs"]]],
  },
  "a linked folder whose target goes": {
    setup: [["write", "root/a.cs"], ["write", "real/old.cs"], ["link", "real", "root/linked"]],
    steps: [[["rm", "real"]], [["write", "real/again.cs"]], [["append", "real/again.cs"]], [["write", "root/b.cs"]], [["append", "real/again.cs"]]],
  },
  "ignored names through a link": {
    setup: [["write", "root/a.cs"], ["write", "real/node_modules/in.js"], ["write", "real/old.cs"], ["link", "real", "root/linked"], ["link", "real", "root/node_modules"]],
    steps: [[["append", "real/node_modules/in.js"], ["append", "real/old.cs"]]],
  },
  // How deep it goes is the system's: 40 links in a path on Linux.
  "a link to the folder it is in": {
    setup: [["write", "root/a.cs"], ["link", "root", "root/loop"]],
    steps: [[["append", "root/a.cs"]]],
  },
  "the root is a link to a file": {
    setup: [["write", "out/target.cs"], ["link", "out/target.cs", "root"]],
    steps: [[["append", "out/target.cs"]], [["rm", "out/target.cs"]]],
  },
};

for (const polling of [false, true]) for (const [name, spec] of Object.entries(cases)) {
  // `chokidar` reads the variable itself.
  if (polling) process.env["CHOKIDAR_USEPOLLING"] = "1";
  const base = mkdtempSync(join(tmpdir(), "links-"));
  for (const op of spec.setup) run(base, op);
  const root = join(base, spec.root ?? "root");
  const trigger = new FileWatchTrigger({ type: "file-watch", name: "watch", action: "look", path: root, debounce: 50, recursive: spec.recursive } as never);
  await new Promise<void>((done) => (trigger as never as { watcher: { on(name: string, call: () => void): void } }).watcher.on("ready", done));
  await sleep(500);
  const atStart = (trigger as never as { lastError?: string }).lastError?.replaceAll(base, "<base>") ?? null;
  const seen: string[][] = [];
  const reported = (trigger as never as { pendingEvents: { path: string; event: string }[] }).pendingEvents;
  const initial = reported.map((e) => `${e.event} ${relative(base, e.path)}`);
  for (const [at, step] of spec.steps.entries()) {
    const from = reported.length;
    for (const op of step) run(base, op);
    // The last step of a root that is a file has nowhere to write to.
    if (name !== "the root is a link to a file") run(base, ["write", `root/fence-${at}.cs`]);
    await sleep(1500);
    const events = new Set(reported.slice(from).map((e) => `${e.event} ${relative(base, e.path)}`));
    // A new file's own writing may or may not be told apart from its making.
    seen.push([...events].filter((e) => !(e.startsWith("change ") && events.has(`add ${e.slice(7)}`))).sort());
  }
  const state = trigger.getState();
  await trigger.dispose();
  record.case(`${polling ? "polling" : "links"}: ${name}`, polling ? "polling" : "links", { setup: spec.setup, recursive: spec.recursive ?? null, steps: spec.steps } as never, () => ({ initial, atStart, seen, state }));
}
delete process.env["CHOKIDAR_USEPOLLING"];

// ---- turns ----------------------------------------------------------------------------------
/** How many microtask turns until `work` settles, and at which turn each event came. */
async function turns(work: (mark: (event: string) => void) => Promise<unknown>) {
  const events: [string, number][] = [];
  let turn = 0;
  let settled = false;
  const done = () => { settled = true; };
  work((event) => events.push([event, turn])).then(done, done);
  while (!settled) {
    await null;
    turn += 1;
  }
  return { events, turns: turn };
}

const quiet = { info() {}, warn() {}, error() {}, debug() {} } as never;
const outcomes: Record<string, string[]> = {
  "all come": [],
  "the provider breaks": ["provider"],
  "the memory breaks": ["memory"],
  "the channel breaks": ["channel"],
  "all break": ["provider", "memory", "channel"],
};
for (const [name, breaks] of Object.entries(outcomes)) {
  const out = await turns((mark) => {
    const make = <T>(what: string, value: T) => async () => {
      mark(`make ${what}`);
      if (breaks.includes(what)) throw new Error(`${what} broke`);
      return value;
    };
    return initializeProviderRuntimeStage({ channelType: "web", config: {} as never, logger: quiet }, {
      initializeAuth: () => ({}) as never,
      resolveAndCacheEmbeddings: async () => ({ cachedProvider: undefined, status: { state: "active" } }) as never,
      initializeAIProvider: make("provider", { manager: { shutdown: () => mark("close provider") }, notices: [] }) as never,
      initializeMemory: make("memory", { shutdown: async () => mark("close memory") }) as never,
      initializeChannel: make("channel", { disconnect: async () => mark("close channel") }) as never,
      isTransientEmbeddingVerificationError: () => false,
    });
  });
  record.case(`turns of the provider stage: ${name}`, "provider-turns", { breaks }, () => out);
}

// From the first listener told to stop until the boot fails.
{
  let mark = (_: string) => {};
  let stopping: () => void = () => {};
  const first = new Promise<void>((done) => { stopping = done; });
  for (const [label, server] of [["web socket", WebSocketDashboardServer], ["prometheus", PrometheusMetrics]] as const) {
    (server.prototype as any).start = async () => {
      if (label === "prometheus") throw new Error("listen EADDRINUSE");
    };
    (server.prototype as any).stop = async () => {
      stopping();
      mark(`stop ${label}`);
    };
  }
  const failing = initializeOpsMonitoringStage(
    {
      config: { bindHost: "127.0.0.1", websocketDashboard: { enabled: true, port: 9100, allowedOrigins: [] }, prometheus: { enabled: true, port: 9100 }, memory: { dbPath: join(tmpdir(), "ops") } } as never,
      logger: quiet,
      metrics: { setToolCallObserver: () => {} } as never,
    },
    { initializeDashboard: async () => undefined, initializeRateLimiter: () => undefined },
  );
  failing.catch(() => {});
  const out = await turns(async (to) => {
    mark = to;
    await first;
    await failing;
  });
  // The turn the wait itself starts at is not the stage's.
  const from = out.events[0]![1];
  record.case("turns of the listeners' stop", "stop-turns", null, () => out.turns - from);
}

// From the abandoned memory's shutdown until the fallback is announced.
{
  let turn = 0;
  let from = 0;
  let took = -1;
  const proto = AgentDBMemory.prototype as any;
  const [initialize, shutdown] = [proto.initialize, proto.shutdown];
  proto.initialize = async () => ({ kind: "err", error: new Error("corrupt") });
  proto.shutdown = async () => { from = turn; };
  const logger = { ...(quiet as object), warn: (message: string) => { if (message.startsWith("AgentDB initialization failed")) took = turn - from; } } as never;
  const home = mkdtempSync(join(tmpdir(), "memory-"));
  const config = loadConfig({ ANTHROPIC_API_KEY: "invented" + "-anthropic", UNITY_PROJECT_PATH: tmpdir(), MEMORY_DB_PATH: home });
  let settled = false;
  initializeMemory(config, logger, undefined).then(() => { settled = true; }, () => { settled = true; });
  while (!settled) {
    // Some of the way there is not a matter of turns.
    for (let i = 0; i < 50 && took < 0; i += 1) {
      await null;
      turn += 1;
    }
    await sleep(1);
  }
  [proto.initialize, proto.shutdown] = [initialize, shutdown];
  record.case("turns of the abandoned memory's shutdown", "shutdown-turns", null, () => took);
}

// ---- the process table ----------------------------------------------------------------------
const editor = "Unity -projectPath /invented/";
for (const [name, stdout] of Object.entries({
  "a carriage return at the very end": `${editor}one\r`,
  "carriage returns before line feeds": `${editor}one\r\n${editor}two\r\n`,
  "a mixture": `${editor}one\r\r\n\r\n\n${editor}two -quit\r\n${editor}three\r`,
  "a carriage return within": `${editor}one\r${editor}two\n`,
})) {
  const deps = { spawnSync: () => ({ stdout, status: 0 }), platform: "darwin", existsSync: () => true, isDirectory: () => true } as const;
  record.case(`projects: ${name}`, "projects", stdout, () => detectActiveUnityProjectPaths(deps));
}

// ---- memory statistics ----------------------------------------------------------------------
{
  const memory = new AgentDBMemory({ dbPath: join(tmpdir(), "stats"), dimensions: 12 } as never);
  record.case("statistics of an AgentDB memory", "stats", "agentdb", () => new AgentDBAdapter(memory).getStats() as never);
  const file = new FileMemoryManager(join(tmpdir(), "file-stats"));
  record.case("statistics of a file memory", "stats", "file", () => file.getStats() as never);
}

// ---- a roster that cannot be written --------------------------------------------------------
{
  const dir = mkdtempSync(join(tmpdir(), "roster-"));
  const path = join(dir, "model-roster.db");
  const earlier = new ModelRoster(path);
  earlier.sync("opencode", ["probed-free"], 0);
  earlier.record("opencode", "probed-free", { state: "passed", responseFormat: true } as never, 1);
  earlier.close();
  const loaded = loadConfig({ ANTHROPIC_API_KEY: "invented" + "-anthropic", UNITY_PROJECT_PATH: tmpdir(), MODEL_PROBES_PER_DAY: "0" });
  const config = { ...loaded, modelIntelligence: { ...loaded.modelIntelligence, dbPath: join(dir, "intelligence.db") } };
  const catalog = { getProviderModels: () => [], onRefresh: () => () => {}, refresh: async () => {} };
  const running = startModelSelection({ config, served: { catalog, seats: { list: () => [] } } as never, logger: quiet });
  const second = new Database(path);
  second.exec("CREATE TRIGGER refuse BEFORE INSERT ON roster BEGIN SELECT RAISE(ABORT, 'no room'); END");
  second.exec("CREATE TRIGGER refuse_update BEFORE UPDATE ON roster BEGIN SELECT RAISE(ABORT, 'no room'); END");
  second.close();
  const provider = { capabilities: {} as never };
  overlayModelShape(provider, "opencode", "probed-free", false);
  let threw: string | null = null;
  try {
    noteResponseFormatRefused(provider);
  } catch (error) {
    threw = (error as Error).message;
  }
  const out = { threw, refused: wasResponseFormatRefused(provider) };
  running?.stop();
  record.case("a refusal the roster cannot take", "roster", null, () => out);
}

record.write();
process.exit(0);

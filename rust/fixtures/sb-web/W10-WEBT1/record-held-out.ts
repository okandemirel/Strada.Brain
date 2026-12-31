// The three scenarios of `record.ts` with other inputs, a client that comes back to a full
// board, and the environment of a check. `held-out.json` holds, per case, the
// inputs and what the original answered; `tests/w10_webt1_held_out.rs` and
// `tests/w10_webt1_verify_env_test.rs` read both. From the
// repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEBT1/record-held-out.ts rust/fixtures/sb-web/W10-WEBT1/held-out.json
import dns from "node:dns";
import net from "node:net";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

const childProcess = createRequire(import.meta.url)("node:child_process");
for (const name of ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork"]) {
  childProcess[name] = () => {
    throw new Error("sb-replay: no other programs while recording");
  };
}
const listen = net.Server.prototype.listen;
const lookup = dns.lookup;
fence((what: string) => new Error(`sb-replay: no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
dns.lookup = ((host: string, ...rest: any[]) => {
  if (host !== "127.0.0.1") throw new Error(`sb-replay: no network while recording (lookup ${host})`);
  return (lookup as any)(host, ...rest);
}) as never;
net.Server.prototype.listen = function (this: net.Server, ...args: any[]) {
  return (listen as any).apply(this, args);
} as never;
syncBuiltinESMExports();

const repository = resolve(import.meta.dirname, "../../../..");
const out = resolve(process.argv[2]!);
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-webt1-")));
process.chdir(root);

const src = `${repository}/src`;
// First, as in the other web recordings: the module graph has a cycle that only this order opens.
await import(`${src}/core/database-backup.js`);
const { createLogger, getLogger } = await import(`${src}/utils/logger.js`);
createLogger("error", join(root, "record.log"));
(getLogger() as any).silent = true;

const { WebChannel } = await import(`${src}/channels/web/channel.js`);
const { TypedEventBus } = await import(`${src}/core/event-bus.js`);
const { createMonitorBridge } = await import(`${src}/dashboard/monitor-bridge.js`);
const { SupervisorBrain } = await import(`${src}/supervisor/supervisor-brain.js`);
const { CapabilityMatcher } = await import(`${src}/supervisor/capability-matcher.js`);
const { ProviderAssigner } = await import(`${src}/supervisor/provider-assigner.js`);
const { CommandHandler } = await import(`${src}/tasks/command-handler.js`);
const { MessageRouter } = await import(`${src}/tasks/message-router.js`);
const { chatInstanceAuthority, chatChannelAccessFromConfig } = await import(`${src}/tasks/command-handler.js`);
const { DashboardServer } = await import(`${src}/dashboard/server.js`);
const { MetricsCollector } = await import(`${src}/dashboard/metrics.js`);
const { setInstanceIdentityStore } = await import(`${src}/channels/web/instance-authorization.js`);

const A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

const realNow = Date.now;
async function until(what: string, done: () => boolean) {
  const start = realNow();
  while (!done()) {
    if (realNow() - start > 60_000) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 5));
  }
}

function socket() {
  const handlers = new Map<string, (payload?: Buffer) => void>();
  const sent: any[] = [];
  return {
    readyState: 1,
    sent,
    send(payload: string) {
      sent.push(JSON.parse(payload));
    },
    close() {
      this.readyState = 3;
      handlers.get("close")?.();
    },
    ping() {},
    terminate() {
      this.close();
    },
    on(event: string, handler: (payload?: Buffer) => void) {
      handlers.set(event, handler);
    },
    say(value: unknown) {
      handlers.get("message")?.(Buffer.from(JSON.stringify(value)));
    },
  };
}

function connect(channel: any, profileId: string) {
  const ws = socket();
  channel.handleWsConnection(ws);
  const identity = channel.identityStore.issue(profileId);
  ws.say({ type: "session_init", profileId: identity.profileId, profileToken: identity.profileToken });
  return ws;
}

/** Times are the machine's: numbers under a time's name, and the elapsed time in a message. */
function mask(value: any, key = ""): any {
  if (typeof value === "number" && (key === "timestamp" || key.endsWith("At"))) return "<time>";
  if (typeof value === "string") return value.replace(/elapsed=\d+ms/g, "elapsed=<time>");
  if (Array.isArray(value)) return value.map((v) => mask(v));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, mask(v, k)]));
  return value;
}

// ─── supervisor runs ─────────────────────────────────────────────────────────

/** Id, parent, depth, task, dependencies. */
type Node = [string, string | null, number, string, string[]];
interface Run {
  name: string;
  request: string;
  /** The tree's own description; the request when the same. */
  described?: string;
  conversationId?: string;
  width: number;
  failureBudget: number;
  providers: string[];
  nodes: Node[];
  /** Node id to its status and output; `throw` is an error of the executor. */
  outcomes: Record<string, [string, string]>;
  /** Node id to verdict and issues, under `always`. */
  verdicts?: Record<string, [string, string[]]>;
}

const runs: Run[] = [
  {
    name: "two leaves and a join, two providers, a request in Turkish",
    request: "Ana menüyü yeniden çiz ve sesi bağla",
    described: "Redraw the main menu and wire the sound",
    conversationId: A,
    width: 2,
    failureBudget: 3,
    providers: ["claude", "gemini"],
    nodes: [
      ["r1", null, 0, "Redraw the main menu and wire the sound", []],
      ["draw", "r1", 1, "Menü arka planını çiz 🎨", []],
      ["sound", "r1", 1, "Ses \"mixer\" ayarını bağla", []],
      ["join", "r1", 1, "Verify the menu in the scene", ["draw", "sound"]],
    ],
    outcomes: { draw: ["ok", "çizildi"], sound: ["ok", "bağlandı"], join: ["ok", "verified"] },
  },
  {
    name: "the first of a chain fails",
    request: "Port the save system",
    conversationId: B,
    width: 1,
    failureBudget: 2,
    providers: ["claude"],
    nodes: [
      ["r2", null, 0, "Port the save system", []],
      ["read", "r2", 1, "Read the old save format", []],
      ["write", "r2", 1, "Write the new save format", ["read"]],
      ["test", "r2", 1, "Test the round trip", ["write"]],
      ["docs", "r2", 1, "Document the format", []],
    ],
    outcomes: { read: ["failed", ""], docs: ["ok", "written"] },
  },
  {
    name: "no conversation, a failure budget of one",
    request: "Clean the project",
    width: 1,
    failureBudget: 1,
    providers: ["claude"],
    nodes: [
      ["r3", null, 0, "Clean the project", []],
      ["one", "r3", 1, "Delete unused materials", []],
      ["two", "r3", 1, "Rename the prefabs", []],
      ["three", "r3", 1, "Rebuild the atlas", []],
    ],
    outcomes: { one: ["failed", "the folder is locked"], two: ["ok", "renamed"], three: ["ok", "rebuilt"] },
  },
  {
    name: "nodes that end skipped, cancelled and in an error",
    request: "Balance the enemies",
    conversationId: "telegram-chat-77",
    width: 3,
    failureBudget: 5,
    providers: ["claude"],
    nodes: [
      ["r4", null, 0, "Balance the enemies", []],
      ["skip", "r4", 1, "Tune the slime", []],
      ["stop", "r4", 1, "Tune the bat", []],
      ["boom", "r4", 1, "Tune the dragon", []],
      ["after", "r4", 1, "Play one round", ["skip"]],
      ["later", "r4", 1, "Write the table", ["stop"]],
    ],
    outcomes: {
      skip: ["skipped", "nothing to tune"],
      stop: ["cancelled", "stopped"],
      boom: ["throw", "the sheet has no dragon row"],
      after: ["ok", "played"],
      later: ["ok", "tabled"],
    },
  },
  {
    name: "every node looked at, one approved, one flagged, one refused",
    request: "Add a pause screen",
    conversationId: A,
    width: 2,
    failureBudget: 3,
    providers: ["claude"],
    nodes: [
      ["r5", null, 0, "Add a pause screen", []],
      ["ui", "r5", 1, "Build the pause panel", []],
      ["input", "r5", 1, "Bind the escape key", []],
      ["time", "r5", 1, "Freeze the time scale", ["ui", "input"]],
    ],
    outcomes: { ui: ["ok", "panel built"], input: ["ok", "key bound"], time: ["ok", "frozen"] },
    verdicts: { ui: ["approve", []], input: ["flag_issues", ["the gamepad is missing"]], time: ["reject", ["animations still run", "audio plays on"]] },
  },
  {
    name: "a plan of the root alone",
    request: "Say hello",
    conversationId: A,
    width: 1,
    failureBudget: 1,
    providers: ["claude"],
    nodes: [["r6", null, 0, "Say hello", []]],
    outcomes: {},
  },
];

const strong = { reasoning: 0.9, vision: 0.9, "code-gen": 0.9, "tool-use": 0.9, "long-context": 0.9, speed: 0.5, cost: 0.4, quality: 0.9, creative: 0.8 };

async function supervisor(run: Run) {
  const channel = new WebChannel() as any;
  const bus = new TypedEventBus();
  const monitor = createMonitorBridge(bus, (message: string) => channel.broadcastRaw(message));
  monitor.start();
  const alice = connect(channel, A);
  const bob = connect(channel, B);
  const [aliceFrom, bobFrom] = [alice.sent.length, bob.sent.length];

  const now = Date.now();
  const tree = {
    rootId: run.nodes[0]![0],
    sessionId: A,
    taskDescription: run.described ?? run.request,
    createdAt: now,
    nodes: new Map(run.nodes.map(([id, parentId, depth, task, dependsOn]) => [id, { id, parentId, depth, task, dependsOn, status: "pending", createdAt: now, updatedAt: now }])),
  };
  const updates: string[] = [];
  const brain = new SupervisorBrain({
    config: {
      enabled: true, complexityThreshold: "complex", maxParallelNodes: run.width, nodeTimeoutMs: 60_000,
      verificationMode: run.verdicts ? "always" : "disabled", verificationBudgetPct: 100, triageProvider: "groq",
      maxFailureBudget: run.failureBudget, diversityCap: 0.6,
    },
    decomposer: { shouldDecompose: () => true, decomposeProactive: async () => tree } as never,
    capabilityMatcher: new CapabilityMatcher(),
    providerAssigner: new ProviderAssigner(run.providers.map((name) => ({ name, model: `${name}-model`, scores: strong }))),
    eventEmitter: bus,
    ...(run.verdicts
      ? {
          verifyNode: async (node: any) => {
            const [verdict, issues] = run.verdicts![node.nodeId]!;
            return { verdict, issues, verifierProvider: "gemini" };
          },
        }
      : {}),
  });
  brain.setExecuteNode(async (node: any) => {
    const [status, output] = run.outcomes[node.id]!;
    if (status === "throw") throw new Error(output);
    return { nodeId: node.id, status, output, artifacts: [], toolResults: [], provider: node.assignedProvider, model: node.assignedModel, cost: 0, duration: 7 };
  });
  const result: any = await brain.execute(run.request, {
    chatId: "chat-1",
    ...(run.conversationId ? { conversationId: run.conversationId } : {}),
    reportUpdate: (markdown: string) => {
      updates.push(markdown);
    },
  });

  const live = { alice: mask(alice.sent.slice(aliceFrom)), bob: mask(bob.sent.slice(bobFrom)) };
  // What each is sent when it comes back, besides its own `connected` frames.
  alice.close();
  bob.close();
  const back = (id: string) => mask(connect(channel, id).sent.filter((m) => m.type !== "connected"));
  const replay = { alice: back(A), bob: back(B) };
  monitor.stop();
  await channel.disconnect();
  const { success, partial, output, totalNodes, succeeded, failed, blocked, skipped } = result;
  return {
    ...live,
    replay,
    updates,
    result: {
      success, partial, output: mask(output), totalNodes, succeeded, failed, blocked, skipped,
      nodes: result.nodeResults.map((n: any) => [n.nodeId, n.status, mask(n.output)]),
    },
  };
}

// ─── sentences about the budget ──────────────────────────────────────────────

interface Sentence {
  name: string;
  /** Who identified itself before anything is said, the owner first. */
  identified: ("owner" | "guest")[];
  speaker: "owner" | "guest" | "stranger";
  text: string;
  stage: "budget_exceeded" | "provider_failed";
  /** What the replay answers when it does not resume. */
  replay?: { status: "not_found" | "error"; reason?: string };
  /** What the budget manager fails with. */
  budgetError?: string;
}

const both: Sentence["identified"] = ["owner", "guest"];
const sentences: Sentence[] = [
  { name: "a guest, in Turkish, asks to go on too", identified: both, speaker: "guest", text: "Bütçeyi 750k arttırdım, devam et", stage: "budget_exceeded" },
  { name: "the owner, in Turkish, asks to go on too", identified: both, speaker: "owner", text: "Bütçeyi 750k arttırdım, devam et", stage: "budget_exceeded" },
  { name: "the owner, in Turkish capitals", identified: both, speaker: "owner", text: "BÜTÇEYİ GÜNCELLEDİM 800K", stage: "budget_exceeded" },
  { name: "a guest, a figure with a comma", identified: both, speaker: "guest", text: "bigger budget 250,5k please", stage: "budget_exceeded" },
  { name: "the owner, a figure with a comma", identified: both, speaker: "owner", text: "bigger budget 250,5k please", stage: "budget_exceeded" },
  { name: "a guest, a figure with thousands separators", identified: both, speaker: "guest", text: "I raised the budget to 1,500,000 tokens", stage: "provider_failed" },
  { name: "the owner, a figure with thousands separators", identified: both, speaker: "owner", text: "I raised the budget to 1,500,000 tokens", stage: "provider_failed" },
  { name: "the owner, above the range", identified: both, speaker: "owner", text: "I raised the budget to 99999999k", stage: "budget_exceeded" },
  { name: "a guest, above the range", identified: both, speaker: "guest", text: "I raised the budget to 99999999k", stage: "budget_exceeded" },
  { name: "the owner, below the range", identified: ["owner"], speaker: "owner", text: "raised the budget to 0.2k", stage: "budget_exceeded" },
  { name: "a guest, no figure but go on", identified: both, speaker: "guest", text: "I increased the budget, continue", stage: "budget_exceeded" },
  { name: "a guest goes on with its own task", identified: both, speaker: "guest", text: "devam et lütfen", stage: "budget_exceeded" },
  { name: "the owner alone", identified: ["owner"], speaker: "owner", text: "increased the budget 300k thanks", stage: "budget_exceeded" },
  { name: "a socket with no session beside an owner", identified: ["owner"], speaker: "stranger", text: "raised budget 300k", stage: "budget_exceeded" },
  { name: "a socket with no session on an instance with no owner", identified: [], speaker: "stranger", text: "raised budget 300k", stage: "budget_exceeded" },
  { name: "the owner, the replay finds nothing", identified: both, speaker: "owner", text: "raised tokens to 640k", stage: "budget_exceeded", replay: { status: "not_found" } },
  { name: "the owner, the replay names a reason", identified: both, speaker: "owner", text: "retry it", stage: "provider_failed", replay: { status: "error", reason: "resume_in_flight" } },
  { name: "the owner, the manager fails", identified: both, speaker: "owner", text: "raised the token limit to 400k", stage: "budget_exceeded", budgetError: "the config file is read-only" },
  { name: "the owner, a request that only mentions it", identified: both, speaker: "owner", text: "Draw a slider that raises the budget to 500k tokens in the shop scene", stage: "budget_exceeded" },
  { name: "a guest, a request that only mentions it", identified: both, speaker: "guest", text: "do not continue, the budget is 500k", stage: "budget_exceeded" },
  { name: "a guest, no figure and no go on", identified: both, speaker: "guest", text: "more tokens", stage: "budget_exceeded" },
];

async function budget(sentence: Sentence) {
  const channel = new WebChannel(3000, 3100) as any;
  const sockets: Record<string, ReturnType<typeof socket>> = {};
  for (const who of sentence.identified) sockets[who] = connect(channel, who === "owner" ? A : B);
  if (sentence.speaker === "stranger") {
    sockets.stranger = socket();
    channel.handleWsConnection(sockets.stranger);
  }
  const names = new Map(Object.entries(sockets).map(([who, ws]) => [String(ws.sent.filter((m) => m.type === "connected").at(-1).chatId), `<${who}-chat>`]));
  const named = (text: string) => [...names].reduce((t, [id, name]) => t.replaceAll(id, name), text);

  const budgetCalls: number[] = [];
  const replays: unknown[] = [];
  const submitted: string[] = [];
  const handler = new CommandHandler({ listTasks: () => [], listActiveTasks: () => [] } as never, channel, undefined, undefined, undefined, undefined, undefined, undefined, undefined, {
    instanceAuthority: chatInstanceAuthority(chatChannelAccessFromConfig({} as never), channel),
  });
  handler.setUnifiedBudgetManager({
    updateConfig: (c: any) => {
      budgetCalls.push(c.interactiveTokenBudget);
      if (sentence.budgetError) throw new Error(sentence.budgetError);
    },
  } as never);
  handler.setTaskCheckpointStore({
    loadLatest: async (chatId: string) => ({ taskId: `task-of-${chatId}`, chatId, stage: sentence.stage, touchedFiles: [], lastUserMessage: "go", timestamp: 1 }),
  } as never);
  handler.setOrchestrator({
    continueFromCheckpoint: async (chatId: string, options: any) => {
      replays.push([named(chatId), named(options.taskId), options.userId === undefined ? null : named(options.userId)]);
      return sentence.replay ?? { status: "resumed", carried: Promise.resolve(true) };
    },
  } as never);
  const router = new MessageRouter({ submit: (...args: any[]) => submitted.push(args[2]), listActiveTasks: () => [] } as never, handler, channel, [], { burstWindowMs: 5, maxBurstMessages: 4 });
  channel.onMessage((msg: unknown) => router.route(msg as never));

  const speaker = sockets[sentence.speaker]!;
  speaker.say({ type: "message", text: sentence.text });
  const said = (ws: ReturnType<typeof socket>) => ws.sent.filter((m) => typeof m.text === "string").map((m) => ({ type: m.type, text: named(m.text) }));
  await until(sentence.name, () => said(speaker).length > 0 || submitted.length > 0);
  // What follows the first answer comes with no pause of its own.
  await new Promise((r) => setTimeout(r, 200));
  const result = { said: Object.fromEntries(Object.entries(sockets).map(([who, ws]) => [who, said(ws)])), budgetCalls, replays, submitted };
  router.dispose();
  await channel.disconnect();
  return result;
}

// ─── the portal in front of the dashboard ────────────────────────────────────

interface Asked {
  name: string;
  to?: "dashboard";
  method: string;
  path: string;
  /** `<portal>` and `<dashboard>` are the ports, `<owner>` and `<guest>` verified pairs' parts. */
  headers: [string, string][];
  /** Text, or a number of `a`. */
  body?: string | number;
}

const VITE = "http://localhost:5173";
const PORTAL = "https://portal.example";
const EXPORT = "/api/monitor/export";
const own: [string, string] = ["Origin", "http://localhost:<portal>"];
const pair = (who: string): [string, string][] => [["X-Strada-Profile-Id", `<${who}-id>`], ["X-Strada-Profile-Token", `<${who}-token>`]];
const origins: [string, string][] = [
  ["upper case", "HTTP://LOCALHOST:5173"],
  ["a path", `${PORTAL}/deep/page?x=1`],
  ["the default port spelled out", `${PORTAL}:443`],
  ["the other scheme", "http://portal.example"],
  ["user info", "https://me@portal.example"],
  ["a trailing dot", "https://portal.example."],
  ["a subdomain", "https://a.portal.example"],
  ["IPv6 loopback on the own port", "http://[::1]:<portal>"],
  ["https on the own port", "https://localhost:<portal>"],
  ["the dashboard's port", "http://127.0.0.1:<dashboard>"],
  ["another loopback address", "http://127.0.0.2:<portal>"],
  ["empty", ""],
  ["no address", "portal.example"],
  ["a file", "file:///tmp/page.html"],
];
const asked: Asked[] = [
  ...origins.flatMap(([name, origin]): Asked[] => [
    { name: `write, origin: ${name}`, method: "POST", path: EXPORT, headers: [["Origin", origin]], body: "{}" },
    { name: `read, referer: ${name}`, method: "GET", path: "/api/monitor/tasks", headers: [["Referer", origin]] },
  ]),
  { name: "trusted origin, foreign referer", method: "POST", path: EXPORT, headers: [["Origin", VITE], ["Referer", "https://other.example/x"]], body: "{}" },
  { name: "foreign origin, own referer", method: "POST", path: EXPORT, headers: [["Origin", "https://other.example"], ["Referer", "http://localhost:<portal>/"]], body: "{}" },
  { name: "two origins, both trusted", method: "POST", path: EXPORT, headers: [["Origin", VITE], ["Origin", PORTAL]], body: "{}" },
  { name: "two referers, the first trusted", method: "POST", path: EXPORT, headers: [["Referer", `${VITE}/a`], ["Referer", "https://other.example/"]], body: "{}" },
  { name: "header names in odd case", method: "POST", path: EXPORT, headers: [["oRiGiN", PORTAL]], body: "{}" },
  { name: "a bearer and no origin", method: "POST", path: EXPORT, headers: [["Authorization", "Bearer invented"], ...pair("owner")], body: "{}" },
  { name: "read with no header", method: "GET", path: "/api/monitor/dag", headers: [] },
  { name: "read with a query", method: "GET", path: "/api/monitor/activity?limit=3", headers: [["Origin", PORTAL]] },
  { name: "read of one task that is not there", method: "GET", path: "/api/monitor/task/none", headers: [own] },
  { name: "read of a write route", method: "GET", path: EXPORT, headers: [own] },
  { name: "unknown route below the prefix", method: "POST", path: "/api/monitor/nothing", headers: [own], body: "{}" },
  { name: "beside the prefix", method: "GET", path: "/api/monitors", headers: [own] },
  { name: "a route that is not passed on", method: "POST", path: "/api/update", headers: [own], body: "{}" },
  { name: "an unknown API", method: "GET", path: "/api/none", headers: [] },
  { name: "dot segments", method: "POST", path: "/api/monitor/../update", headers: [own], body: "{}" },
  { name: "encoded dot segments", method: "POST", path: "/api/monitor/%2E%2e/update", headers: [own], body: "{}" },
  { name: "one encoded dot", method: "POST", path: "/api/monitor/%2e/export", headers: [own], body: "{}" },
  { name: "an encoded slash", method: "POST", path: "/api/monitor%2Fexport", headers: [own], body: "{}" },
  { name: "a trailing slash", method: "POST", path: `${EXPORT}/`, headers: [own], body: "{}" },
  { name: "a broken escape", method: "GET", path: "/api/monitor/%E0%A4%A", headers: [own] },
  { name: "an encoded letter", method: "POST", path: "/api/monitor/expor%74", headers: [own], body: "{}" },
  { name: "PUT", method: "PUT", path: EXPORT, headers: [own], body: "{}" },
  { name: "DELETE", method: "DELETE", path: EXPORT, headers: [own] },
  { name: "PATCH", method: "PATCH", path: EXPORT, headers: [own], body: "{}" },
  { name: "OPTIONS", method: "OPTIONS", path: EXPORT, headers: [own] },
  { name: "HEAD", method: "HEAD", path: EXPORT, headers: [own] },
  { name: "write to a read route", method: "POST", path: "/api/metrics", headers: [own], body: "{}" },
  { name: "no body", method: "POST", path: EXPORT, headers: [own] },
  { name: "a body that is no JSON", method: "POST", path: EXPORT, headers: [own], body: "{nope" },
  { name: "a body of exactly 64 KiB", method: "POST", path: EXPORT, headers: [own], body: 65_536 },
  { name: "a body one byte above", method: "POST", path: EXPORT, headers: [own], body: 65_537 },
  { name: "a foreign host", method: "POST", path: EXPORT, headers: [["Host", "other.example"], ["Origin", VITE]], body: "{}" },
  { name: "the trusted origin's host", method: "POST", path: EXPORT, headers: [["Host", "portal.example"], ["Origin", PORTAL]], body: "{}" },
  { name: "the trusted origin's host in capitals and with a port", method: "GET", path: "/api/monitor/tasks", headers: [["Host", "PORTAL.example:8443"]] },
  { name: "daemon start as nobody", method: "POST", path: "/api/daemon/start", headers: [own], body: "{}" },
  { name: "daemon start as the guest", method: "POST", path: "/api/daemon/start", headers: [own, ...pair("guest")], body: "{}" },
  { name: "daemon start as the owner", method: "POST", path: "/api/daemon/start", headers: [own, ...pair("owner")], body: "{}" },
  { name: "daemon start as the owner with the guest's token", method: "POST", path: "/api/daemon/start", headers: [own, ["X-Strada-Profile-Id", "<owner-id>"], ["X-Strada-Profile-Token", "<guest-token>"]], body: "{}" },
  { name: "budget settings as the guest from a trusted origin", method: "POST", path: "/api/budget/config", headers: [["Origin", PORTAL], ...pair("guest")], body: "{}" },
  { name: "budget settings as the owner", method: "POST", path: "/api/budget/config", headers: [["Origin", PORTAL], ...pair("owner")], body: "{}" },
  { name: "dashboard, the portal's port", to: "dashboard", method: "POST", path: EXPORT, headers: [own], body: "{}" },
  { name: "dashboard, the portal's referer", to: "dashboard", method: "POST", path: EXPORT, headers: [["Referer", "http://127.0.0.1:<portal>/monitor"]], body: "{}" },
  { name: "dashboard, a trusted origin's referer", to: "dashboard", method: "POST", path: EXPORT, headers: [["Referer", `${VITE}/monitor`]], body: "{}" },
  { name: "dashboard, read from a foreign page", to: "dashboard", method: "GET", path: "/api/monitor/tasks", headers: [["Origin", "https://other.example"]] },
  { name: "dashboard, a foreign host", to: "dashboard", method: "GET", path: "/api/monitor/tasks", headers: [["Host", "other.example"]] },
];

/** The bytes the Rust tests' client sends, so that both servers read the same request. */
function send(port: number, request: Asked, headers: [string, string][]): Promise<{ status: number; headers: [string, string][]; body: string }> {
  const body = typeof request.body === "number" ? "a".repeat(request.body) : (request.body ?? "");
  const lines = [`${request.method} ${request.path} HTTP/1.1`, "Connection: close"];
  if (!headers.some(([n]) => n.toLowerCase() === "host")) lines.push(`Host: 127.0.0.1:${port}`);
  for (const [name, value] of headers) lines.push(`${name}: ${value}`);
  if (body.length > 0 || request.method !== "GET") lines.push(`Content-Length: ${body.length}`);
  return new Promise((done, fail) => {
    const socket = net.connect(port, "127.0.0.1", () => socket.write(`${lines.join("\r\n")}\r\n\r\n${body}`));
    const chunks: Buffer[] = [];
    socket.on("data", (chunk) => chunks.push(chunk));
    socket.on("error", fail);
    socket.on("end", () => {
      const text = Buffer.concat(chunks).toString();
      const end = text.indexOf("\r\n\r\n");
      const [first, ...rest] = text.slice(0, end).split("\r\n");
      const got = rest.map((l): [string, string] => [l.slice(0, l.indexOf(":")).toLowerCase(), l.slice(l.indexOf(":") + 1).trim()]);
      let payload = text.slice(end + 4);
      if (got.some(([n, v]) => n === "transfer-encoding" && v === "chunked")) {
        let out = "";
        for (let rest = Buffer.from(payload); ; ) {
          const line = rest.indexOf("\r\n");
          const size = line < 0 ? 0 : parseInt(rest.subarray(0, line).toString(), 16);
          if (!size) break;
          out += rest.subarray(line + 2, line + 2 + size).toString();
          rest = rest.subarray(line + 4 + size);
        }
        payload = out;
      }
      done({ status: Number(first!.split(" ")[1]), headers: got.filter(([n]) => !FRAMING.includes(n)).sort(([a], [b]) => (a < b ? -1 : 1)), body: payload });
    });
  });
}
const FRAMING = ["date", "connection", "keep-alive", "transfer-encoding", "content-length"];

async function proxy() {
  setInstanceIdentityStore({ verify: () => false, ownerProfileId: () => undefined, has: () => false, count: () => 0 });
  const probe = net.createServer();
  await new Promise<void>((done) => probe.listen(0, "127.0.0.1", done));
  const portal = (probe.address() as net.AddressInfo).port;
  await new Promise<void>((done) => probe.close(() => done()));
  const server = new DashboardServer(0, new MetricsCollector(), () => undefined, () => false, [portal], "127.0.0.1", []) as any;
  await server.start();
  const dashboard = server.server.address().port as number;
  const channel = new WebChannel(portal, dashboard, { bindHost: "127.0.0.1", allowedHosts: [], trustedOrigins: [VITE, PORTAL] }) as any;
  const owner = channel.identityStore.issue(A);
  const guest = channel.identityStore.issue(B);
  await channel.connect();
  const values: [string, string][] = [
    ["<portal>", String(portal)], ["<dashboard>", String(dashboard)],
    ["<owner-id>", owner.profileId], ["<owner-token>", owner.profileToken],
    ["<guest-id>", guest.profileId], ["<guest-token>", guest.profileToken],
  ];
  const results = [];
  for (const request of asked) {
    const headers = request.headers.map(([n, v]): [string, string] => [n, values.reduce((t, [name, value]) => t.replaceAll(name, value), v)]);
    const reply = await send(request.to === "dashboard" ? dashboard : portal, request, headers);
    results.push({ input: request, original: reply });
  }
  await channel.disconnect();
  await server.stop();
  setInstanceIdentityStore(null);
  return results;
}

// ─── a client that comes back ────────────────────────────────────────────────

/** Frames after the board's own, all of the client's origin; then what is said while away. */
const away = { name: "more frames than are kept, then a text and a stream while away", incremental: 203, text: "While you were away", stream: ["one", "one two"] };

async function comesBack(input: typeof away) {
  const channel = new WebChannel() as any;
  const first = connect(channel, A);
  const { chatId, reconnectToken, profileId, profileToken } = first.sent.filter((m) => m.type === "connected").at(-1);
  channel.broadcastRaw(JSON.stringify({ type: "monitor:dag_init", origin: A, payload: { rootId: "r", nodes: [{ id: "n" }], edges: [] } }));
  for (let i = 0; i < input.incremental; i++) channel.broadcastRaw(JSON.stringify({ type: "monitor:task_update", origin: A, payload: { rootId: "r", nodeId: `n${i}` } }));
  first.close();
  await channel.sendText(chatId, input.text);
  const stream = await channel.startStreamingMessage(chatId);
  await channel.updateStreamingMessage(chatId, stream, input.stream[0]);
  const again = socket();
  channel.handleWsConnection(again);
  again.say({ type: "reconnect", chatId, reconnectToken, profileId, profileToken });
  await channel.updateStreamingMessage(chatId, stream, input.stream[1]);
  const frames = again.sent.map((m) => (m.type === "connected" ? { type: m.type, same: m.chatId === chatId } : { ...m, ...(m.streamId ? { streamId: "<stream>" } : {}), ...(m.messageId ? { messageId: "<id>" } : {}) }));
  await channel.disconnect();
  return frames;
}

// ─── the environment of a check ──────────────────────────────────────────────

/** All are set to the case's value; what is left of them is sorted. */
const names = [
  "PATH", "Path", "PATHEXT", "HOME", "HOMEBREW_PREFIX", "HOME_api_key", "home", "USER", "USERNAME", "USERCREDENTIALS", "user", "LANG", "LANGUAGE", "LC_ALL", "LC", "lc_all",
  "TZ", "TZDIR", "TERM", "TERM_PROGRAM", "TERMINFO", "TERM_SESSION_ID", "NODE_ENV", "NODE_OPTIONS", "NODE", "NODE_AUTH_TOKEN", "NODE_AUTH_TOKENS", "NODE_TOKEN_FILE", "NODE_SECRET",
  "NODE_SECRETS", "NODE_API_KEY_PATH", "NODE_DATABASE_URL", "npm_config_registry", "npm_config_Password", "npm_config_authToken", "npm_config__auth", "npm_config_x_Secret", "npm_token",
  "npm_CredentialHelper", "NPM_CONFIG_LOGLEVEL", "npm", "SHELL", "OPENAI_BASE", "AWS_REGION", "DATABASE_URL", "GHP_X", "XOXB", "TMP", "EDITOR",
  "NODE_PA\u00dfWORD", "NODE_PA\u017f\u017fWORD", "npm_credent\u0131al", "npm_\u017fecret", "npm_x_\u017fecret", "NODE_x_to\u212aen", "NODE_\u00c9TAT", "USER_\u0130D",
];

function environment(value: string) {
  const channel = new WebChannel() as any;
  for (const name of Object.keys(process.env)) delete process.env[name];
  for (const name of names) process.env[name] = value;
  return Object.keys(channel.buildVerifySpawnEnv()).sort();
}

const cases = { back: [{ input: away, original: await comesBack(away) }], supervisor: [] as unknown[], budget: [] as unknown[], proxy: await proxy() };
for (const run of runs) cases.supervisor.push({ input: run, original: await supervisor(run) });
for (const sentence of sentences) cases.budget.push({ input: sentence, original: await budget(sentence) });
// Last, since it empties the environment.
Object.assign(cases, { environment: ["", "v"].map((value) => ({ input: { value, names }, original: environment(value) })) });
// One case a line.
const lines = Object.entries(cases).map(([name, list]) => `${JSON.stringify(name)}: [\n${list.map((c) => JSON.stringify(c)).join(",\n")}\n]`);
writeFileSync(out, `{\n${lines.join(",\n")}\n}\n`);
process.exit(0);

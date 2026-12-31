// What the original sends in the three cases W10-WEBT1 ports: the frames of a supervisor run,
// the answers to the guest's and the owner's budget sentence, and the answers of the portal in
// front of the real dashboard. It listens on loopback, so it is run directly and not through
// `record.mjs`; from the repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEBT1/record.ts rust/fixtures/sb-web/W10-WEBT1/cases.json
import dns from "node:dns";
import net from "node:net";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { request } from "node:http";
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

/** Times are the machine's: every number under a time's name is masked. */
function mask(value: any, key = ""): any {
  if (typeof value === "number" && /(^|At$)timestamp$|At$|^timestamp$/.test(key)) return "<time>";
  if (Array.isArray(value)) return value.map((v) => mask(v));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, mask(v, k)]));
  return value;
}

async function supervisor() {
  const channel = new WebChannel() as any;
  const bus = new TypedEventBus();
  const monitor = createMonitorBridge(bus, (message: string) => channel.broadcastRaw(message));
  monitor.start();
  const alice = connect(channel, A);
  const bob = connect(channel, B);
  const [aliceFrom, bobFrom] = [alice.sent.length, bob.sent.length];

  const now = Date.now();
  const nodes = [
    ["sup-root", null, 0, "Fix the secret payment exploit", []],
    ["rotate", "sup-root", 1, "Rotate the secret payment key", []],
    ["patch", "sup-root", 1, "Patch the secret exploit in StoreManager", ["rotate"]],
  ] as const;
  const tree = {
    rootId: "sup-root",
    sessionId: A,
    taskDescription: "Fix the secret payment exploit",
    createdAt: now,
    nodes: new Map(nodes.map(([id, parentId, depth, task, dependsOn]) => [id, { id, parentId, depth, task, dependsOn, status: "pending", createdAt: now, updatedAt: now }])),
  };
  const brain = new SupervisorBrain({
    config: { enabled: true, complexityThreshold: "complex", maxParallelNodes: 2, nodeTimeoutMs: 5_000, verificationMode: "disabled", verificationBudgetPct: 15, triageProvider: "groq", maxFailureBudget: 3, diversityCap: 0.6 },
    decomposer: { shouldDecompose: () => true, decomposeProactive: async () => tree } as never,
    capabilityMatcher: new CapabilityMatcher(),
    providerAssigner: new ProviderAssigner([{ name: "claude", model: "sonnet", scores: { reasoning: 0.9, vision: 0.9, "code-gen": 0.9, "tool-use": 0.9, "long-context": 0.9, speed: 0.5, cost: 0.4, quality: 0.9, creative: 0.8 } }]),
    eventEmitter: bus,
  });
  brain.setExecuteNode(async (node: any) => ({
    nodeId: node.id,
    status: node.id === "patch" ? "failed" : "ok",
    output: node.id === "patch" ? "the secret vault refused the patch" : "done",
    artifacts: [], toolResults: [], provider: "claude", model: "sonnet", cost: 0, duration: 1,
  }));
  await brain.execute("Fix the secret payment exploit", { chatId: "chat-alice", conversationId: A });
  const result = { alice: mask(alice.sent.slice(aliceFrom)), bob: mask(bob.sent.slice(bobFrom)) };
  monitor.stop();
  await channel.disconnect();
  return result;
}

async function budget() {
  const channel = new WebChannel(3000, 3100) as any;
  const owner = connect(channel, A);
  const guest = connect(channel, B);
  const budgetCalls: unknown[] = [];
  let resumes = 0;
  const handler = new CommandHandler({} as never, channel, undefined, undefined, undefined, undefined, undefined, undefined, undefined, {
    instanceAuthority: chatInstanceAuthority(chatChannelAccessFromConfig({} as never), channel),
  });
  handler.setUnifiedBudgetManager({ updateConfig: (c: unknown) => budgetCalls.push(c) } as never);
  handler.setTaskCheckpointStore({
    loadLatest: async (chatId: string) => ({ taskId: `task-of-${chatId}`, chatId, stage: "budget_exceeded", touchedFiles: [], lastUserMessage: "go", timestamp: 1 }),
  } as never);
  handler.setOrchestrator({
    continueFromCheckpoint: async () => {
      resumes += 1;
      return { status: "resumed", carried: Promise.resolve(true) };
    },
  } as never);
  const router = new MessageRouter({ submit: () => {}, listActiveTasks: () => [] } as never, handler, channel, [], { burstWindowMs: 5, maxBurstMessages: 4 });
  channel.onMessage((msg: unknown) => router.route(msg as never));
  const said = (ws: ReturnType<typeof socket>) => ws.sent.filter((m) => typeof m.text === "string").map((m) => ({ type: m.type, text: m.text }));
  const ids = new Map<string, string>([[owner.sent[0].chatId, "<owner-chat>"], [guest.sent[0].chatId, "<guest-chat>"]]);
  const named = (frames: { type: string; text: string }[]) => frames.map((f) => ({ type: f.type, text: [...ids].reduce((t, [id, name]) => t.replaceAll(id, name), f.text) }));

  guest.say({ type: "message", text: "I raised the budget to 100000k" });
  await until("the refusal", () => said(guest).some((f) => f.text.startsWith("Refused:")));
  const afterGuest = { budgetCalls: [...budgetCalls], resumes };
  owner.say({ type: "message", text: "I raised the budget to 100000k" });
  await until("the resume", () => resumes === 1);
  await new Promise((r) => setTimeout(r, 200));
  const result = { guest: named(said(guest)), owner: named(said(owner)), afterGuest, budgetCalls, resumes };
  router.dispose();
  await channel.disconnect();
  return result;
}

function send(port: number, headers: Record<string, string>): Promise<{ status: number; body: string }> {
  return new Promise((done, fail) => {
    const req = request({ host: "127.0.0.1", port, method: "POST", path: "/api/monitor/export", headers: { "Content-Type": "application/json", ...headers } }, (res) => {
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (chunk: string) => (body += chunk));
      res.on("end", () => done({ status: res.statusCode ?? 0, body }));
    });
    req.on("error", fail);
    req.end("{}");
  });
}

async function proxy() {
  const VITE = "http://localhost:5173";
  const PROXY = "https://portal.example";
  setInstanceIdentityStore({ verify: () => false, ownerProfileId: () => undefined, has: () => false, count: () => 0 });
  const probe = net.createServer();
  await new Promise<void>((done) => probe.listen(0, "127.0.0.1", done));
  const portalPort = (probe.address() as net.AddressInfo).port;
  await new Promise<void>((done) => probe.close(() => done()));
  const dashboard = new DashboardServer(0, new MetricsCollector(), () => undefined, () => false, [portalPort], "127.0.0.1", []) as any;
  await dashboard.start();
  const dashboardPort = dashboard.server.address().port as number;
  const channel = new WebChannel(portalPort, dashboardPort, { bindHost: "127.0.0.1", allowedHosts: [], trustedOrigins: [VITE, PROXY] });
  await channel.connect();
  const cases: [string, "portal" | "dashboard", Record<string, string>][] = [
    ["vite", "portal", { Origin: VITE }],
    ["reverse proxy", "portal", { Origin: PROXY }],
    ["referer", "portal", { Referer: `${VITE}/monitor` }],
    ["own page", "portal", { Origin: "<own>" }],
    ["another process", "portal", { Origin: "http://localhost:9999" }],
    ["next vite", "portal", { Origin: "http://localhost:5174" }],
    ["foreign site", "portal", { Origin: "https://evil.example" }],
    ["sandboxed frame", "portal", { Origin: "null" }],
    ["header-less", "portal", {}],
    ["dashboard direct", "dashboard", { Origin: PROXY }],
    ["dashboard header-less", "dashboard", {}],
  ];
  const results = [];
  for (const [name, to, headers] of cases) {
    const sent = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k, v === "<own>" ? `http://127.0.0.1:${portalPort}` : v]));
    const reply = await send(to === "portal" ? portalPort : dashboardPort, sent);
    results.push({ name, to, headers, status: reply.status, body: reply.body });
  }
  await channel.disconnect();
  await dashboard.stop();
  setInstanceIdentityStore(null);
  return results;
}

const cases = { supervisor: await supervisor(), budget: await budget(), proxy: await proxy() };
writeFileSync(out, `${JSON.stringify(cases, null, 1)}\n`);
process.exit(0);

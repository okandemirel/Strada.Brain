// Records the original dashboard server's answers with services registered, on a loopback port:
// request bodies of odd types, queries, throwing services and the order of the calls they get.
//
// Like `record.ts` it cuts the network off but for 127.0.0.1 itself. Run it from the repository
// root with a scrubbed environment, then escape what looks like a key:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEB3/record-held-out.ts rust/fixtures/sb-web/W10-WEB3/held-out.json
//   node --import tsx rust/crates/sb-replay/node/escape-keys.ts rust/fixtures/sb-web/W10-WEB3/held-out.json
//
// Every stand-in answers from the setup's `table`, "service.method" to `{returns}` or `{throws}`;
// a method that is not in it does not exist. Each step keeps the calls it caused.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import dns from "node:dns";
import { createRequire, syncBuiltinESMExports } from "node:module";
import net, { connect } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import Database from "better-sqlite3";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";
import { servers } from "./held-out-cases.ts";

const childProcess = createRequire(import.meta.url)("node:child_process");
for (const name of ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork"]) {
  childProcess[name] = () => {
    throw new Error("sb-replay: no other programs while recording");
  };
}
const listen = net.Server.prototype.listen;
const lookup = dns.lookup;
const refused = (what: string) => new Error(`sb-replay: no network while recording (${what})`);
fence(refused, ({ host }: { host?: string }) => host === "127.0.0.1");
dns.lookup = ((host: string, ...rest: any[]) => {
  if (host !== "127.0.0.1") throw refused(`lookup ${host}`);
  return (lookup as any)(host, ...rest);
}) as never;
net.Server.prototype.listen = listen;
syncBuiltinESMExports();

const START = Date.parse("2026-03-04T05:06:07.000Z");
let clock = START;
Date.now = () => clock;
process.on("unhandledRejection", (error) => { calls.push(`unhandled ${(error as Error).message}`); });
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-web3-")));
process.env["STRADA_HOME"] = join(root, "home");

const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
(await load("utils/logger")).createLogger("error", join(root, "record.log"));
const { DashboardServer } = await load("dashboard/server");
const { MetricsCollector } = await load("dashboard/metrics");
const { setInstanceIdentityStore } = await load("channels/web/instance-authorization");
const { DaemonStorage } = await load("daemon/daemon-storage");
const { ApprovalQueue } = await load("daemon/security/approval-queue");
const { CircuitBreaker } = await load("daemon/resilience/circuit-breaker");
const { WebhookTrigger } = await load("daemon/triggers/webhook-trigger");
const { TriggerRegistry } = await load("daemon/trigger-registry");
const { BudgetTracker } = await load("daemon/budget/budget-tracker");
const { UnifiedBudgetManager } = await load("budget/unified-budget-manager");
const { TierRouter } = await load("agents/multi/delegation/tier-router");
const { RateLimiter } = await load("security/rate-limiter");
const { LearningStorage } = await load("learning/storage/learning-storage");
const { MetricsStorage } = await load("metrics/metrics-storage");
const { GoalStorage } = await load("goals/goal-storage");

const identities: Record<string, unknown> = {
  none: { verify: () => false, ownerProfileId: () => undefined, has: () => false, count: () => 0 },
  shared: {
    verify: (id: string, token: string) => (id === "p-owner" || id === "p-guest") && token === `t-${id}`,
    ownerProfileId: () => "p-owner",
    has: (id: string) => id === "p-owner" || id === "p-guest",
    count: () => 2,
  },
};

type Json = any;
let table: Record<string, Json> = {};
let calls: string[] = [];
const note = (name: string, given: unknown[]) => {
  // The port's `force` is a plain boolean: one left out is the same as `false`.
  // A trigger's name is well formed there, whatever was asked.
  const args = name === "control.stopAgent" ? given.map((a) => a || undefined)
    : name === "heartbeat.fireNow" ? given.map((a) => (a as Json).toWellFormed()) : given;
  const plain = JSON.parse(JSON.stringify(args.filter((a) => !(a instanceof AbortSignal)), (_, v) =>
    v instanceof Map ? Object.fromEntries([...v].sort()) : v instanceof Set ? [...v] : v)) as unknown[];
  while (plain.length > 0 && plain.at(-1) === null) plain.pop();
  calls.push(`${name} ${JSON.stringify(plain)}`);
};
const ASYNC = new Set(["providers.listAvailableWithModels", "providers.refreshCatalog", "providers.setPreference",
  "souls.saveProfile", "souls.deleteProfile", "users.setAutonomousMode", "users.isAutonomousMode",
  "tools.tryStradaMcpReconnect", "digest.sendDigest", "notifications.notify", "control.stopAgent",
  "control.startAgent", "engine.preview", "engine.runCycle", "engine.undo", "readiness.checkReadiness",
  "updater.requestImmediateCheck"]);
const revive: Record<string, (value: Json) => unknown> = {
  "sessions.getSessions": (v) => new Map(v.map(([id, at, n]: Json) => [id, { lastActivity: new Date(at), messageCount: n }])),
  "usages.getAllAgentUsages": (v) => new Map(v),
};
function answer(key: string): unknown {
  const how = table[key];
  if ("throws" in how) throw new Error(how.throws);
  const value = how.returns === undefined ? undefined : structuredClone(how.returns);
  return revive[key] ? revive[key]!(value) : value;
}
const fake = (service: string, extra: Record<string, unknown> = {}) => new Proxy(extra, {
  get(target, name) {
    if (typeof name !== "string" || name in target) return target[name as string];
    const key = `${service}.${name}`;
    if (!(key in table)) return undefined;
    return (...args: unknown[]) => {
      note(key, args);
      if (!ASYNC.has(key)) return answer(key);
      if (table[key].hangs) return new Promise(() => {});
      return (async () => answer(key))();
    };
  },
});

/** The bytes answered, none when nothing came for a while. */
function ask(port: number, wire: Buffer): Promise<Buffer> {
  return new Promise((done) => {
    const chunks: Buffer[] = [];
    const socket = connect(port, "127.0.0.1", () => socket.write(wire));
    const timer = setTimeout(() => { socket.destroy(); done(Buffer.concat(chunks)); }, 1_500);
    socket.on("data", (chunk) => chunks.push(chunk));
    socket.on("end", () => { clearTimeout(timer); socket.destroy(); done(Buffer.concat(chunks)); });
    socket.on("error", () => { clearTimeout(timer); done(Buffer.concat(chunks)); });
  });
}

/** `[status, content type, body]`, or null when nothing was answered. */
function parse(raw: Buffer) {
  if (raw.length === 0) return null;
  const split = raw.indexOf("\r\n\r\n");
  const head = raw.subarray(0, split).toString("latin1");
  let body = raw.subarray(split + 4);
  if (/^transfer-encoding: chunked/im.test(head)) {
    const parts: Buffer[] = [];
    for (let at = 0; ;) {
      const end = body.indexOf("\r\n", at);
      const size = parseInt(body.subarray(at, end).toString(), 16);
      if (!size) break;
      parts.push(body.subarray(end + 2, end + 2 + size));
      at = end + 2 + size + 2;
    }
    body = Buffer.concat(parts);
  }
  const text = body.toString("utf-8")
    .replace(/"uptime":[0-9.e+-]+/g, "\"uptime\":<n>")
    .replace(/"(startTime|cumulativeUptimeMs|firstBootTs)":[0-9.e+-]+/g, "\"$1\":<n>")
    .replace(/"timestamp":\d{12,}/g, "\"timestamp\":<n>")
    .replace(/^(\{"status":.*"timestamp":)"[^"]+"/, "$1<time>")
    .replaceAll(JSON.stringify(root).slice(1, -1), "<root>").replaceAll(root, "<root>");
  return [Number(head.split(" ")[1]), /^content-type: (.*)$/im.exec(head)?.[1]?.trim() ?? null, text];
}

const recorded = [];
for (const [index, { name, setup, steps }] of servers.entries()) {
  const s = setup as Record<string, Json>;
  table = structuredClone(s.table ?? {});
  calls = [];
  setInstanceIdentityStore(identities[s.identity ?? "none"] as never);
  const dir = join(root, String(index));
  mkdirSync(dir, { recursive: true });
  const has = (service: string) => (s.services as string[] ?? []).includes(service);
  const when = <T>(service: string, value: () => T): T | undefined => (has(service) ? value() : undefined);
  const metrics = new MetricsCollector();
  for (const [tool, ms, ok, error] of s.toolCalls ?? []) metrics.recordToolCall(tool, ms, ok, error);
  const server = new DashboardServer(0, metrics, () => s.memoryStats, () => false, [], "127.0.0.1", [],
    join(dir, "operator.json"), undefined);

  // The databases, each filled by the setup's statements.
  const paths: Record<string, string> = {};
  const opened: Record<string, any> = {};
  const kinds: Record<string, any> = { daemon: DaemonStorage, learning: LearningStorage, metrics: MetricsStorage, goals: GoalStorage };
  for (const [kind, statements] of Object.entries(s.databases ?? {}) as [string, string[]][]) {
    paths[kind] = join(dir, `${kind}.db`);
    opened[kind] = new kinds[kind](paths[kind]);
    opened[kind].initialize();
    const db = new Database(paths[kind]!);
    for (const statement of statements) db.exec(statement);
    db.close();
  }
  const rows = new Map<string, string>();
  const ledger = {
    setBudgetConfig: (k: string, v: string) => { calls.push(`ledger ${k}=${v}`); rows.set(k, v); },
    getBudgetConfig: (k: string) => rows.get(k),
    getAllBudgetConfig: () => Object.fromEntries(rows),
    insertBudgetEntry() {}, insertBudgetEntryWithAgent() {},
    sumBudgetSince: () => 0, sumBudgetBySource: () => ({}), sumBudgetForSource: () => 0, sumBudgetSinceForAgent: () => 0,
    getDailyHistory: (since: number) => { calls.push(`ledger.getDailyHistory ${Math.round((Date.now() - since) / 86_400_000)}d`); return []; },
    setDaemonState: (k: string) => { calls.push(`state ${k}`); }, getDaemonState: () => undefined,
  };
  const queue = when("queue", () => new ApprovalQueue(opened.daemon, 30));
  const breakers = new Map((s.breakers ?? []).map(([n, failures]: [string, number]) => {
    const breaker = new CircuitBreaker(2, 1000, 3000);
    for (let i = 0; i < failures; i++) breaker.recordFailure();
    return [n, breaker];
  }));
  const heartbeat = when("heartbeat", () => fake("heartbeat", { getCircuitBreaker: (n: string) => breakers.get(n) }));
  const registry = new TriggerRegistry();
  for (const [n, type, state, next] of s.triggers ?? []) {
    registry.register({
      metadata: { name: n, description: n, type }, shouldFire: () => false, onFired() {},
      getNextRun: () => (next === null ? null : new Date(next)), getState: () => state,
    });
  }
  const hooks = new Map((s.webhooks ?? []).map((n: string) => [n, new WebhookTrigger(n, "do it")]));

  server.registerServices({
    memoryManager: when("memory", () => fake("memory")), channel: when("channel", () => fake("channel", { name: s.channelName })),
    metricsStorage: opened.metrics, learningStorage: opened.learning, goalStorage: opened.goals,
    projectScopeFingerprint: s.fingerprint, chainResilienceConfig: s.resilience,
  });
  server.registerAgentServices({ agentManager: when("agents", () => fake("agents")), agentBudgetTracker: when("usages", () => fake("usages")) });
  if (has("delegationLog")) server.registerDelegationServices(fake("delegationLog"), fake("delegations"));
  server.registerConsolidationDeploymentServices({
    consolidationEngine: when("consolidation", () => fake("consolidation")),
    deploymentExecutor: when("deployment", () => fake("deployment")), readinessChecker: when("readiness", () => fake("readiness")),
  });
  server.registerExtendedServices({
    toolRegistry: when("tools", () => fake("tools")), orchestratorSessions: when("sessions", () => fake("sessions")),
    soulLoader: when("souls", () => fake("souls")), configSnapshot: s.config && (() => structuredClone(s.config)),
    providerManager: when("providers", () => fake("providers")), userProfileStore: when("users", () => fake("users")),
    embeddingStatusProvider: when("embedding", () => fake("embedding")), taskManager: when("tasks", () => fake("tasks")),
  });
  if (has("router")) server.setProviderRouter(fake("router"));
  if (has("skills")) server.registerSkillManager(fake("skills"));
  if (s.limits) server.setRateLimiter(new RateLimiter(s.limits));
  if (has("budget")) server.setUnifiedBudgetManager(new UnifiedBudgetManager(ledger, { emit() {} }, {}));
  const tiers = when("tiers", () => new TierRouter({ local: "a", cheap: "b", standard: "c", premium: "d" }));
  server.setDaemonContext({
    heartbeatLoop: has("looping") ? heartbeat : undefined, registry: s.triggers && registry, approvalQueue: queue,
    webhookTriggers: s.webhooks && hooks, webhookSecret: s.webhooks && "the-hook-secret", daemonStorage: opened.daemon,
    capabilityManifest: s.manifest, startupNotices: s.notices, historyDepth: s.historyDepth, triggerFireRetentionDays: s.retentionDays,
    autoUpdater: when("updater", () => fake("updater")),
    cliContext: when("cli", () => ({
      heartbeatLoop: heartbeat, registry, budgetTracker: new BudgetTracker(ledger, { dailyBudgetUsd: 1, warnPct: 0.8 }),
      approvalQueue: queue, storage: opened.daemon, config: {},
      digestReporter: when("digest", () => fake("digest")), notificationRouter: when("notifications", () => fake("notifications")),
      agentManager: when("control", () => fake("control")), tierRouter: tiers, consolidationEngine: when("engine", () => fake("engine")),
    })) as never,
  });
  for (const [file, text] of Object.entries(s.home ?? {}) as [string, string][]) {
    mkdirSync(join(root, "home"), { recursive: true });
    writeFileSync(join(root, "home", file), text);
  }

  await server.start();
  const port = (server as unknown as { boundPort: number }).boundPort;
  let job = "{JOB}";
  const answers: unknown[] = [];
  const known = new Map<string, number>();
  const taken = [];
  for (const step of steps as Record<string, Json>[]) {
    calls = [];
    if (step.advance) clock += step.advance;
    for (const [key, how] of Object.entries(step.table ?? {})) how === null ? delete table[key] : table[key] = how;
    if (step.path === undefined) {
      let read: unknown;
      if (step.sql) {
        const db = new Database(paths[step.db]!);
        read = step.write ? void db.exec(step.sql) : db.prepare(step.sql).all();
        db.close();
      }
      if (step.hook) {
        const hook = hooks.get(step.hook) as any;
        read = hook.previewFireDescription(new Date());
        hook.onFired(new Date());
      }
      if (step.file) read = existsSync(join(root, "home", step.file)) ? readFileSync(join(root, "home", step.file), "utf-8") : null;
      if (step.tier) read = tiers.getOverride?.(step.tier) ?? tiers.resolve?.(step.tier) ?? null;
      taken.push(read === undefined ? step : { ...step, read: JSON.stringify(read) });
      continue;
    }
    const { method, path, headers, body, hex } = step;
    const payload = hex !== undefined ? Buffer.from(hex, "hex") : Buffer.from(body ?? "");
    const sends = hex !== undefined || body !== undefined;
    const all = [...(headers.some(([k]: string[]) => k === "Host") ? [] : [["Host", `127.0.0.1:${port}`]]),
      ...(method === "GET" ? [] : [["Origin", `http://127.0.0.1:${port}`]]), ...headers];
    const head = [`${method} ${path.replaceAll("{JOB}", job)} HTTP/1.1`, ...all.map(([k, v]) => `${k}: ${v}`),
      ...(sends ? [`Content-Length: ${payload.length}`] : []), "Connection: close", "", ""].join("\r\n");
    const got = parse(await ask(port, Buffer.concat([Buffer.from(head, "latin1"), payload])));
    if (got) {
      job = /"jobId":"([0-9a-f-]{36})"/.exec(got[2] as string)?.[1] ?? job;
      got[2] = (got[2] as string).replaceAll(job, "<job>");
    }
    const key = JSON.stringify(got);
    let at = known.get(key);
    if (at === undefined) { at = answers.push(got) - 1; known.set(key, at); }
    taken.push({ ...step, ...(got ? {} : { silent: true }), answer: at, ...(calls.length > 0 ? { calls } : {}) });
  }
  await server.stop();
  recorded.push({ name, setup: s, steps: taken, answers });
}
writeFileSync(resolve(process.argv[2]!), JSON.stringify({ clock: START, servers: recorded }));
process.exit(0);

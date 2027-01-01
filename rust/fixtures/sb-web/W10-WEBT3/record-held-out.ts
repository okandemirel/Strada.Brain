// Records the original dashboard server on requests given byte by byte, on a loopback port: the
// operator credential and its file, the gates, bodies held open while something else happens,
// connections that carry several requests, jobs, and the settings and people routes over their
// own databases. Whole response heads, the calls the services get and the log lines are kept.
//
// It cuts the network off but for 127.0.0.1 itself. Run it from the repository root with a
// scrubbed environment, then escape what looks like a key:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEBT3/record-held-out.ts rust/fixtures/sb-web/W10-WEBT3/held-out.json
//   node --import tsx rust/crates/sb-replay/node/escape-keys.ts rust/fixtures/sb-web/W10-WEBT3/held-out.json
//
// Every stand-in answers from the setup's `table`, "service.method" to `{returns}` or `{hangs}`.
// Nothing here waits a fixed time for an answer: the last request of a connection closes it, and
// a held request is one the server has answered `100 Continue`.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import dns from "node:dns";
import { createRequire, syncBuiltinESMExports } from "node:module";
import net, { connect, type Socket } from "node:net";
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

type Json = any;
// Ahead of the machine's own clock, which the libraries below the dashboard read in the port.
const START = 4_000_000_000_000;
let clock = START;
Date.now = () => clock;
let calls: string[] = [];
process.on("unhandledRejection", (error) => { calls.push(`unhandled ${(error as Error).message}`); });
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-webt3-")));
process.env["STRADA_HOME"] = join(root, "home");
// The machine's own home folder is never looked into.
process.env["HOME"] = join(root, "user");

const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
const { createLogger, getLogRingBuffer } = await load("utils/logger");
const logger = createLogger("debug", join(root, "record.log"));
for (const transport of logger.transports) if (transport.name === "console") transport.silent = true;
const { DashboardServer } = await load("dashboard/server");
const { MetricsCollector } = await load("dashboard/metrics");
const { setInstanceIdentityStore } = await load("channels/web/instance-authorization");
const { DaemonStorage } = await load("daemon/daemon-storage");
const { ApprovalQueue } = await load("daemon/security/approval-queue");
const { CircuitBreaker } = await load("daemon/resilience/circuit-breaker");
const { TriggerRegistry } = await load("daemon/trigger-registry");
const { BudgetTracker } = await load("daemon/budget/budget-tracker");
const { UnifiedBudgetManager } = await load("budget/unified-budget-manager");
const { TierRouter } = await load("agents/multi/delegation/tier-router");
const { RateLimiter } = await load("security/rate-limiter");
const { UserProfileStore } = await load("memory/unified/user-profile-store");

/** `[issued identities, the owner]`; a method named in `fails` throws. */
const IDENTITIES: Record<string, { ids: string[]; owner?: string; fails?: string[] }> = {
  none: { ids: [] }, shared: { ids: ["p-owner", "p-guest"], owner: "p-owner" }, sole: { ids: ["p-owner"], owner: "p-owner" },
  ownerless: { ids: ["p-owner", "p-guest"] }, guests: { ids: ["p-guest"] },
  broken: { ids: [], fails: ["verify", "ownerProfileId", "has", "count"] }, half: { ids: ["p-owner", "p-guest"], owner: "p-owner", fails: ["count"] },
};
function identities(kind: string) {
  const { ids, owner, fails = [] } = IDENTITIES[kind]!;
  const asked = <T>(name: string, given: unknown[], value: T): T => {
    calls.push(`identity.${name} ${JSON.stringify(given)}`);
    if (fails.includes(name)) throw new Error("identities are locked");
    return value;
  };
  return {
    verify: (id: string, token: string) => asked("verify", [id, token], ids.includes(id) && token === `t-${id}`),
    ownerProfileId: () => asked("ownerProfileId", [], owner), has: (id: string) => asked("has", [id], ids.includes(id)), count: () => asked("count", [], ids.length),
  };
}

let table: Record<string, Json> = {};
const note = (name: string, given: unknown[]) => {
  // The port's `force` is a plain boolean: one left out is the same as `false`.
  const args = name === "control.stopAgent" ? given.map((a) => a || undefined) : given;
  const plain = JSON.parse(JSON.stringify(args.filter((a) => !(a instanceof AbortSignal)))) as unknown[];
  while (plain.length > 0 && plain.at(-1) === null) plain.pop();
  calls.push(`${name} ${JSON.stringify(plain)}`);
};
const ASYNC = new Set(["souls.saveProfile", "souls.deleteProfile", "digest.sendDigest", "notifications.notify", "control.stopAgent",
  "control.startAgent", "engine.preview", "engine.runCycle", "engine.undo", "readiness.checkReadiness"]);
const fake = (service: string, extra: Record<string, unknown> = {}) => new Proxy(extra, {
  get(target, name) {
    if (typeof name !== "string" || name in target) return target[name as string];
    const key = `${service}.${name}`;
    if (!(key in table)) return undefined;
    return (...args: unknown[]) => {
      note(key, args);
      const how = table[key];
      const value = how.returns === undefined ? undefined : structuredClone(how.returns);
      if (!ASYNC.has(key)) return value;
      return how.hangs ? new Promise(() => {}) : Promise.resolve(value);
    };
  },
});

const CONTINUE = "HTTP/1.1 100 Continue\r\n\r\n";
class Client {
  private readonly socket: Socket;
  private raw = Buffer.alloc(0);
  private wake: () => void = () => {};
  private ended = false;
  private readonly open: Promise<void>;
  constructor(port: number) {
    this.socket = connect(port, "127.0.0.1");
    this.socket.setNoDelay(true);
    this.open = new Promise((done) => { this.socket.once("connect", done); this.socket.once("error", () => done()); });
    this.socket.on("data", (chunk) => { this.raw = Buffer.concat([this.raw, chunk]); this.wake(); });
    for (const event of ["end", "error", "close"]) this.socket.on(event, () => { this.ended = true; this.wake(); });
  }
  async write(parts: string[]): Promise<void> {
    await this.open;
    for (const part of parts) {
      if (this.ended) return;
      await new Promise<void>((done) => { this.socket.write(Buffer.from(part, "latin1"), () => done()); });
    }
  }
  /** Reads until `until` is there, or the connection has ended; everything read is handed over. */
  async read(until?: string): Promise<Buffer> {
    while (!this.ended && !(until !== undefined && this.raw.includes(until))) await new Promise<void>((done) => { this.wake = done; });
    const got = this.raw;
    this.raw = Buffer.alloc(0);
    return got;
  }
  leave(): void { this.socket.destroy(); }
}

const reachable = (port: number) => new Promise<boolean>((done) => {
  const socket = connect(port, "127.0.0.1", () => { socket.destroy(); done(true); });
  socket.on("error", () => done(false));
});

/** Each answer as `[head, body]`; a chunked body is joined. */
function answersOf(raw: Buffer): [string, string][] {
  const out: [string, string][] = [];
  while (raw.length > 0) {
    const split = raw.indexOf("\r\n\r\n");
    if (split < 0) { out.push([raw.toString("latin1"), ""]); break; }
    const head = raw.subarray(0, split).toString("latin1");
    raw = raw.subarray(split + 4);
    const body: Buffer[] = [];
    const length = /^content-length: (\d+)$/im.exec(head);
    if (raw.subarray(0, 5).toString() === "HTTP/") {
      // An answer without a body, whatever its head announces.
    } else if (/^transfer-encoding: chunked$/im.test(head) && raw.length > 0) {
      for (;;) {
        const end = raw.indexOf("\r\n");
        const size = parseInt(raw.subarray(0, end).toString(), 16);
        body.push(raw.subarray(end + 2, end + 2 + size));
        raw = raw.subarray(end + 4 + size);
        if (!size) break;
      }
    } else {
      const size = length ? Math.min(Number(length[1]), raw.length) : raw.length;
      body.push(raw.subarray(0, size));
      raw = raw.subarray(size);
    }
    out.push([head.replace(/^Date: .*$/m, "Date: <date>"), Buffer.concat(body).toString("utf-8")]);
  }
  return out;
}

const recorded = [];
for (const [index, { name, setup, steps }] of servers.entries()) {
  const s = setup as Record<string, Json>;
  table = structuredClone(s.table ?? {});
  calls = [];
  setInstanceIdentityStore(identities(s.identity) as never);
  const dir = join(root, String(index));
  mkdirSync(dir, { recursive: true });
  let credential: string | undefined = join(dir, "state", "locks", "operator.json");
  if (s.credential === "none") credential = undefined;
  if (s.credential === "directory") mkdirSync(join(credential!, "kept"), { recursive: true });
  if (s.credential === "stale") {
    mkdirSync(join(credential!, ".."), { recursive: true });
    writeFileSync(credential!, "of another run");
    chmodSync(credential!, 0o644);
  }
  if (s.credential === "below a file") writeFileSync(join(dir, "state"), "a file");

  const path = join(dir, "daemon.db");
  const sql = (statement: string, writes: boolean) => {
    const db = new Database(path);
    try {
      return writes ? void db.exec(statement) : db.prepare(statement).all();
    } finally {
      db.close();
    }
  };
  const storage = new DaemonStorage(path);
  storage.initialize();
  const profiles = s.users ? new UserProfileStore(new Database(path)) : undefined;
  for (const statement of s.database ?? []) sql(statement, true);
  const has = (service: string) => (s.services as string[]).includes(service);
  const when = (service: string) => (has(service) ? fake(service) : undefined);
  const rows = new Map<string, string>();
  const ledger = {
    setBudgetConfig: (k: string, v: string) => { calls.push(`ledger ${k}=${v}`); rows.set(k, v); },
    getBudgetConfig: (k: string) => rows.get(k), getAllBudgetConfig: () => Object.fromEntries(rows),
    insertBudgetEntry() {}, insertBudgetEntryWithAgent() {},
    sumBudgetSince: () => 0, sumBudgetBySource: () => ({}), sumBudgetForSource: () => 0, sumBudgetSinceForAgent: () => 0,
    getDailyHistory: (since: number) => { calls.push(`ledger.getDailyHistory ${Math.round((Date.now() - since) / 86_400_000)}d`); return []; },
    setDaemonState: (k: string) => { calls.push(`state ${k}`); }, getDaemonState: () => undefined,
  };
  const breakers = new Map((s.breakers ?? []).map(([n, failures]: [string, number]) => {
    const breaker = new CircuitBreaker(2, 1000, 3000);
    for (let i = 0; i < failures; i++) breaker.recordFailure();
    return [n, breaker];
  }));
  const queue = new ApprovalQueue(storage, 30);

  const logged = () => getLogRingBuffer().length;
  let seen = logged();
  const server = new DashboardServer(0, new MetricsCollector(), () => undefined, () => false, s.ports ?? [], "127.0.0.1", s.hosts ?? [], credential, s.token);
  server.registerExtendedServices({ soulLoader: when("souls"), userProfileStore: profiles, configSnapshot: s.config && (() => structuredClone(s.config)) });
  server.registerConsolidationDeploymentServices({ readinessChecker: when("readiness") });
  if (s.limits) server.setRateLimiter(new RateLimiter(s.limits));
  if (has("budget")) server.setUnifiedBudgetManager(new UnifiedBudgetManager(ledger, { emit() {} }, {}));
  server.setDaemonContext({
    approvalQueue: queue, daemonStorage: storage,
    cliContext: {
      heartbeatLoop: fake("heartbeat", { getCircuitBreaker: (n: string) => breakers.get(n) }), registry: new TriggerRegistry(), budgetTracker: new BudgetTracker(ledger, { dailyBudgetUsd: 1, warnPct: 0.8 }),
      approvalQueue: queue, storage, config: {}, digestReporter: when("digest"), notificationRouter: when("notifications"), agentManager: when("control"),
      tierRouter: new TierRouter({ local: "a", cheap: "b", standard: "c", premium: "d" }), consolidationEngine: when("engine"),
    } as never,
  });

  let port = 0;
  let operator = "{OPERATOR}";
  const known: Record<string, string> = {};
  const fill = (text: string) => text.replace(/\{(\w+)\}/g, (whole, key: string) => ({ PORT: String(port), OPERATOR: operator, ...known })[key] ?? whole);
  const mask = (text: string) => {
    for (const [key, value] of Object.entries({ ...known, OPERATOR: operator })) if (value.length > 30) text = text.replaceAll(value, `<${key}>`);
    return text.replaceAll(JSON.stringify(root).slice(1, -1), "<root>").replaceAll(root, "<root>").replaceAll(`127.0.0.1:${port}`, "127.0.0.1:<port>")
      .replace(/operator\.json\.[\w.]+\.tmp/g, "operator.json.<tmp>").replace(/"remainingMs":\d+/g, "\"remainingMs\":<n>")
      // The databases below the dashboard keep the machine's time.
      .replace(/("decision":"\w+","timestamp":)\d+/g, "$1<n>")
      .replace(/"timestamp":"[^"]+","channel":"dashboard","uptime":[0-9.e+-]+/, "\"timestamp\":<time>,\"channel\":\"dashboard\",\"uptime\":<n>");
  };
  const lines = () => {
    const fresh = getLogRingBuffer().slice(seen);
    seen = logged();
    return fresh.map(({ level, message, meta }: Json) => mask(`${level} ${message}${meta ? ` ${JSON.stringify(meta)}` : ""}`));
  };
  const file = () => {
    if (credential === undefined || !existsSync(credential)) return "no file";
    const about = statSync(credential);
    if (about.isDirectory()) return "a directory";
    const text = readFileSync(credential, "utf-8");
    const said = /^(\{"baseUrl":".*","pid":)(\d+)(,"token":")([\w-]{43})("\}\n *)$/.exec(text);
    if (!said) return `${(about.mode & 0o777).toString(8)} ${text}`;
    if (Number(said[2]) !== process.pid) throw new Error("not this process");
    return mask(`${(about.mode & 0o777).toString(8)} ${said[1]}<pid>${said[3]}<token>${said[5]}`);
  };
  const start = async () => {
    await server.start();
    port = (server as Json).boundPort;
    if (operator !== "{OPERATOR}") known["OLD"] = operator;
    operator = (server as Json).operatorToken ?? "{OPERATOR}";
  };
  await start();
  const taken: Json[] = [{ start: true, logs: lines() }];
  let stopped: Promise<void> | undefined;
  const held = new Map<string, { client: Client; rest: string }>();
  const texts: string[] = [];
  const share = (text: string) => { const at = texts.indexOf(text); return at < 0 ? texts.push(text) - 1 : at; };
  for (const step of steps as Record<string, Json>[]) {
    calls = [];
    let got: Json;
    if (step.advance) clock += step.advance;
    for (const [key, how] of Object.entries(step.table ?? {})) table[key] = how;
    if (step.limits) server.setRateLimiter(new RateLimiter(step.limits));
    if (step.keep) known[step.keep] = known["JOB"]!;
    if (step.sql) got = sql(step.sql, !!step.write);
    if (step.credential) got = file();
    if (step.clash) {
      const other = join(dir, "other.json");
      const second = new DashboardServer(port, new MetricsCollector(), () => undefined, () => false, [], "127.0.0.1", [], other, "x");
      const error = await second.start().then(() => "started", (e: Error) => mask(e.message));
      await second.stop();
      got = [error, existsSync(other)];
    }
    if (step.stopping) {
      stopped = server.stop();
      while (existsSync(credential!) || await reachable(port)) await new Promise((done) => { setTimeout(done, 5); });
    }
    if (step.stopped) await stopped;
    if (step.restart) { await server.stop(); await start(); }
    let raw: Buffer | undefined;
    if (step.hold) {
      const client = new Client(port);
      await client.write((step.wire as string[]).map(fill));
      if ((await client.read(CONTINUE)).toString("latin1") !== CONTINUE) throw new Error(`${name}: not held`);
      held.set(step.hold, { client, rest: fill(step.rest) });
    } else if (step.finish) {
      const { client, rest } = held.get(step.finish)!;
      await client.write([rest]);
      raw = await client.read();
    } else if (step.wire) {
      const client = new Client(port);
      await client.write((step.wire as string[]).map(fill));
      if (step.leave) client.leave();
      else raw = await client.read();
    }
    if (raw) {
      const answers = answersOf(raw);
      known["JOB"] = /"jobId":"([0-9a-f-]{36})"/.exec(answers.map(([, body]) => body).join("\n"))?.[1] ?? known["JOB"] ?? "none";
      got = answers.map((pair) => pair.map((text) => share(mask(text))));
    }
    const logs = lines();
    taken.push({ ...step, ...(got === undefined ? {} : { got }), ...(calls.length > 0 ? { calls: calls.map(mask) } : {}), ...(logs.length > 0 ? { logs } : {}) });
  }
  const { tamper } = s;
  if (tamper === "removed") rmSync(credential!);
  else if (tamper) writeFileSync(credential!, tamper === "same" ? readFileSync(credential!) : readFileSync(credential!, "utf-8") + tamper);
  await server.stop();
  taken.push({ stop: true, got: file(), logs: lines() });
  await server.stop();
  recorded.push({ name, setup: s, steps: taken, texts });
}
writeFileSync(resolve(process.argv[2]!), JSON.stringify({ clock: START, servers: recorded }));
try {
  rmSync(root, { recursive: true, force: true });
} catch (error) {
  // Windows keeps an open database's folder; what was recorded stands.
  if (process.platform !== "win32") throw error;
}
process.exit(0);

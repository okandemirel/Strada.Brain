// Records the original dashboard server's answers on a loopback port: a route table probe (every
// route, asked by every kind of caller), header traps, the shared-instance refusals, the redacted
// configuration and the rate limits under a set clock.
//
// It listens on loopback, so it is not run through `record.mjs`, which refuses that. It cuts the
// network off but for 127.0.0.1 itself. Run it from the repository root with a scrubbed
// environment, then escape what looks like a key:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEB3/record.ts rust/fixtures/sb-web/W10-WEB3/cases.json
//   node --import tsx rust/crates/sb-replay/node/escape-keys.ts rust/fixtures/sb-web/W10-WEB3/cases.json
//
// Each server is described by a setup the replay builds the same way; each step is one request
// written on a socket as it stands, or a move of the clock.
import { mkdtempSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import dns from "node:dns";
import { createRequire, syncBuiltinESMExports } from "node:module";
import net, { connect } from "node:net";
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
const refused = (what: string) => new Error(`sb-replay: no network while recording (${what})`);
fence(refused, ({ host }: { host?: string }) => host === "127.0.0.1");
dns.lookup = ((host: string, ...rest: any[]) => {
  if (host !== "127.0.0.1") throw refused(`lookup ${host}`);
  return (lookup as any)(host, ...rest);
}) as never;
net.Server.prototype.listen = listen;
syncBuiltinESMExports();
const out = resolve(process.argv[2]!);

const src = "../../../../src";
let clock = Date.parse("2026-03-04T05:06:07.000Z");
Date.now = () => clock;
process.on("unhandledRejection", () => {});

const { createLogger } = await import(`${src}/utils/logger.js`);
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-web3-")));
createLogger("error", join(root, "record.log"));
const { DashboardServer } = await import(`${src}/dashboard/server.js`);
const { MetricsCollector } = await import(`${src}/dashboard/metrics.js`);
const { setInstanceIdentityStore } = await import(`${src}/channels/web/instance-authorization.js`);

const TOKEN = "dashboard-token-of-the-probe";

// ---- the route table ------------------------------------------------------------------------
type Route = [string, string, string?];
const gets = [
  "/api/metrics", "/api/goals", "/api/agent-metrics", "/api/maintenance", "/api/chain-resilience",
  "/api/agents", "/api/delegations", "/api/consolidation", "/api/deployment", "/api/learning/health",
  "/api/learning/decisions", "/api/learning/decisions?limit=5", "/api/config", "/api/tools",
  "/api/channels", "/api/sessions", "/api/logs", "/api/identity", "/api/memory", "/api/system/boot",
  "/api/daemon", "/api/daemon?x=1", "/api/triggers", "/api/triggers?x=1", "/api/daemon/audit",
  "/api/daemon/digest/preview", "/api/daemon/notifications", "/api/daemon/jobs/job-1",
  "/api/consolidation/preview", "/api/providers/available", "/api/providers/available?x=1",
  "/api/providers/active", "/api/providers/capabilities", "/api/providers/intelligence",
  "/api/providers/models", "/api/models/scores", "/api/rag/status", "/api/agent-activity",
  "/api/personality", "/api/personality?chatId=c1", "/api/user/autonomous?chatId=c1",
  "/api/user/autonomousXYZ?chatId=c1", "/api/vaults", "/api/vaults/v1/stats", "/api/skills",
  "/api/skills?x=1", "/api/budget", "/api/budget?x=1", "/api/budget/history", "/api/budget/config",
  "/api/settings/rate-limits", "/api/settings/voice", "/api/mcp/status", "/api/mcp/reconnect",
  "/api/monitor/dag", "/api/monitor/activity", "/api/monitor/tasks", "/api/canvas/sess-1",
  "/api/canvas/project/p1", "/api/workspace/change-review", "/api/workspace/change-review/rev-1",
  "/api/workspace/history", "/api/workspace/files", "/api/workspace/file?path=a", "/api/workspace/nothing",
  "/api/unknown", "/nothing", "/", "/?x=1", "/health", "/health?x=1", "/ready",
];
const posts = [
  "/api/daemon/start", "/api/daemon/stop", "/api/daemon/approvals/a1/approve",
  "/api/daemon/approvals/a1/deny", "/api/update", "/api/webhook", "/api/daemon/trigger",
  "/api/daemon/circuit/reset", "/api/daemon/budget/reset", "/api/daemon/digest/send",
  "/api/daemon/notify", "/api/delegations/tier", "/api/consolidation/run", "/api/consolidation/undo",
  "/api/deployment/check", "/api/providers/switch", "/api/models/refresh",
  "/api/providers/models/refresh", "/api/routing/preset", "/api/personality/profiles",
  "/api/personality/switch", "/api/user/autonomous?chatId=c1", "/api/user/autonomousXYZ?chatId=c1",
  "/api/vaults", "/api/vaults/v1/search", "/api/vaults/v1/sync", "/api/skills/install",
  "/api/skills/a-skill/enable", "/api/skills/a-skill/disable", "/api/budget/config",
  "/api/settings/rate-limits", "/api/settings/voice", "/api/mcp/reconnect", "/api/monitor/task/t1/gate",
  "/api/workspace/change-review/rev-1/decisions", "/api/workspace/file", "/api/unknown", "/", "/health",
];
const others: Route[] = [
  ["DELETE", "/api/personality/profiles/mine"], ["DELETE", "/api/personality/profiles/default"],
  ["DELETE", "/api/personality/profiles/%E0%A4%A"], ["DELETE", "/api/vaults/v1"],
  ["DELETE", "/api/canvas/sess-1"], ["PUT", "/api/canvas/sess-1"], ["PUT", "/api/budget/config"],
  ["PATCH", "/api/daemon/start"], ["HEAD", "/api/metrics"], ["OPTIONS", "/api/daemon/start"],
  ["POST", "/api/skills/%E0%A4%A/enable"], ["POST", "/api/daemon/approvals/%E0%A4%A/approve"],
  ["GET", "/api/vaults/%E0%A4%A/stats"], ["GET", "/api/workspace/change-review/%E0%A4%A"],
  ["GET", "/api/canvas/%E0%A4%A"], ["GET", "/api/workspace/history/%E0%A4%A"],
];
const routes: Route[] = [
  ...gets.map((p): Route => ["GET", p]),
  ...posts.map((p): Route => ["POST", p, "{}"]),
  ...others,
];

// ---- callers --------------------------------------------------------------------------------
type Headers = [string, string][];
const LOCAL: [string, string] = ["Host", "127.0.0.1:{PORT}"];
const SELF: [string, string] = ["Origin", "http://127.0.0.1:{PORT}"];
const callers: Record<string, Headers> = {
  page: [LOCAL, SELF],
  bare: [LOCAL],
  wrong: [LOCAL, SELF, ["Authorization", "Bearer not-the-token"]],
  bearer: [LOCAL, ["Authorization", `Bearer ${TOKEN}`]],
  operator: [LOCAL, ["X-Strada-Operator-Token", "{OPERATOR}"]],
  host: [["Host", "elsewhere.example"], SELF],
  origin: [LOCAL, ["Origin", "http://elsewhere.example"]],
};

const request = (method: string, path: string, headers: Headers, body?: string, silent?: boolean) =>
  ({ method, path, headers, ...(body === undefined ? {} : { body }), ...(silent ? { silent } : {}) });
const probe = () => routes.flatMap(([method, path, body]) =>
  Object.values(callers).map((headers) => request(method, path, headers, body)));

const traps = () => {
  const post = (headers: Headers, path = "/api/daemon/stop") => request("POST", path, headers, "{}");
  return [
    post([["hOsT", "127.0.0.1:{PORT}"], ["aUtHoRiZaTiOn", `Bearer ${TOKEN}`]]),
    post([LOCAL, ["Authorization", `Bearer ${TOKEN}`], ["Authorization", "Bearer second"]]),
    post([LOCAL, ["Authorization", "Bearer first"], ["Authorization", `Bearer ${TOKEN}`]]),
    post([LOCAL, ["Authorization", TOKEN]]),
    post([LOCAL, ["Authorization", "Bearer "]]),
    post([LOCAL, ["Authorization", `bearer ${TOKEN}`]]),
    post([LOCAL, SELF, ["Origin", "http://elsewhere.example"]]),
    post([LOCAL, ["Referer", "http://127.0.0.1:{PORT}/page"]]),
    post([LOCAL, ["Referer", "http://elsewhere.example/page"]]),
    post([LOCAL, ["Origin", "null"]]),
    post([LOCAL, ["Origin", ""]]),
    post([LOCAL, ["Origin", "http://localhost:{PORT}"]]),
    post([LOCAL, ["Origin", "http://127.0.0.1:1"]]),
    post([["Host", "localhost"], SELF]),
    post([["Host", "[::1]:{PORT}"], SELF]),
    post([["Host", "127.0.0.1:{PORT}"], ["Host", "elsewhere.example"], SELF]),
    post([["Host", "elsewhere.example"], ["Host", "127.0.0.1:{PORT}"], SELF]),
    post([LOCAL, ["x-strada-operator-token", "{OPERATOR}"], ["x-strada-operator-token", "{OPERATOR}"]], "/api/daemon/trigger"),
    post([LOCAL, ["x-strada-operator-token", "{OPERATOR}"], ["Origin", "http://elsewhere.example"]], "/api/daemon/trigger"),
    post([LOCAL, ["x-strada-operator-token", "{OPERATOR}"], SELF], "/api/daemon/trigger"),
    post([LOCAL, ["x-strada-operator-token", "{OPERATOR}x"]], "/api/daemon/trigger"),
    post([LOCAL, ["x-strada-operator-token", "{OPERATOR}"]], "/api/daemon/trigger?x=1"),
    request("GET", "/api/webhook", [LOCAL]),
    request("POST", "/api/webhookx", [LOCAL, SELF], "{}"),
    request("POST", "/api/webhook?x=1", [LOCAL], "{}"),
  ];
};

// Bodies that are falsy, not an object or not JSON, on routes that read one.
const bodies = () => {
  const out = [];
  for (const path of ["/api/skills/install", "/api/personality/switch", "/api/providers/switch",
    "/api/budget/config", "/api/settings/rate-limits", "/api/user/autonomous?chatId=c1"]) {
    for (const body of ["", "not json", "0", "false", "null", "\"\"", "1", "[]", "{}"]) {
      const silent = ["0", "false", "null", "\"\""].includes(body);
      out.push(request("POST", path, callers.page!, body, silent));
    }
    out.push(request("POST", path, callers.page!, `{"pad":"${"x".repeat(70_000)}"}`));
  }
  return out;
};

// ---- servers --------------------------------------------------------------------------------
interface Setup {
  token?: boolean;
  identity: "none" | "shared" | "broken";
  projectRoot?: boolean;
  config?: unknown;
  webhookRate?: string;
  updater?: boolean;
}
const identities = {
  none: { verify: () => false, ownerProfileId: () => undefined, has: () => false, count: () => 0 },
  shared: {
    verify: (id: string, token: string) => id === "p-owner" && token === "t-owner" || id === "p-guest" && token === "t-guest",
    ownerProfileId: () => "p-owner",
    has: (id: string) => id === "p-owner" || id === "p-guest",
    count: () => 2,
  },
  broken: (() => {
    const fail = () => { throw new Error("identity database is locked"); };
    return { verify: fail, ownerProfileId: fail, has: fail, count: fail };
  })(),
};

const fake = (name: string) => `sk-${"ant"}-api03-${name}${"Q".repeat(40)}`;
const config = {
  apiKey: "abcdefghijklmnop", shortKey: "12345678", nineKey: "123456789", emptyToken: "", nullSecret: null,
  numberPassword: 1234567890123, boolAuth: true, listCredential: ["one-entry", "two-entry"],
  objectAuth: { user: "a" }, mongoUri: "mongodb://user:pw@db.example/x", sentryDsn: "https://k@s.example/1",
  KEYBOARD_LAYOUT: "qwerty-layout", monkey: "banana-split-long", surrogateKey: "abc\u{1F600}defgh\u{1F600}ij",
  plain: "hello", note: `the key is ${fake("note")} here`, header: "Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345",
  env: { HOME_DIR: "/somewhere/long/enough", SHORT: "x", NESTED: { inner: "nested-value-long", list: ["first-long-value", 7] } },
  "mcp.env.NAME": "dotted-env-value", environment: "production", ENV: "upper-env-value-long",
  mcpServers: [{ name: "one", env: { ANYTHING: "value-under-env-map" }, args: ["--token", fake("arg")], apiToken: "zzzzzzzzzzzz" }, "text", 3, null],
  nested: { deeper: { password: "hunter2-hunter2", list: [{ secretValue: "s".repeat(20) }] } },
  autonomousDefaultEnabled: true, autonomousDefaultHours: 500.7,
};

const debounce = () => {
  const out: unknown[] = [];
  for (const path of ["/api/models/refresh", "/api/update"]) {
    for (const advance of [0, 0, 1, 29_999, 29_999, 1, 1_000]) {
      out.push({ advance }, request("POST", path, callers.bearer!, "{}"));
    }
  }
  const hook = (secret: string) => request("POST", "/api/webhook", [LOCAL, ["X-Webhook-Secret", secret]], "{}");
  out.push(hook("the-hook-secret"), hook("the-hook-secret"), hook("the-hook-secret"), hook("wrong-secret"));
  for (const advance of [59_999, 1, 0, 0]) out.push({ advance }, hook("the-hook-secret"));
  return out;
};

const servers = [
  { name: "open", setup: { identity: "none" }, steps: [...probe(), ...traps(), ...bodies()] },
  { name: "token", setup: { token: true, identity: "none" }, steps: [...probe(), ...traps()] },
  { name: "shared", setup: { identity: "shared" }, steps: owners() },
  { name: "broken", setup: { identity: "broken" }, steps: owners() },
  { name: "config", setup: { token: true, identity: "none", config }, steps: [
    request("GET", "/api/config", callers.bearer!), request("GET", "/api/user/autonomous?chatId=c1", callers.bearer!),
  ] },
  { name: "limits", setup: { token: true, identity: "none", webhookRate: "2/min", updater: true }, steps: debounce() },
];

function owners() {
  const who = (id: string, token: string): Headers => [["x-strada-profile-id", id], ["X-Strada-Profile-Token", token]];
  return ([...posts.map((p) => ["POST", p]), ["DELETE", "/api/vaults/v1"], ["PUT", "/api/budget/config"]] as Route[])
    .flatMap(([method, path]) => [[], who("p-owner", "t-owner"), who("p-guest", "t-guest"), who("p-guest", "wrong")]
      .map((identity) => request(method!, path!, [...callers.page!, ...identity], "{}")));
}

// ---- the client ------------------------------------------------------------------------------
function ask(port: number, wire: Buffer, silent: boolean): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    const socket = connect(port, "127.0.0.1", () => socket.write(wire));
    const timer = setTimeout(() => {
      socket.destroy();
      silent ? resolve(Buffer.concat(chunks)) : reject(new Error(`no answer to ${wire.toString().slice(0, 200)}`));
    }, silent ? 1_000 : 60_000);
    socket.on("data", (chunk) => chunks.push(chunk));
    socket.on("end", () => { clearTimeout(timer); socket.destroy(); resolve(Buffer.concat(chunks)); });
    socket.on("error", () => { clearTimeout(timer); resolve(Buffer.concat(chunks)); });
  });
}

const KEPT = ["content-type", "cache-control", "pragma", "expires", "content-security-policy",
  "x-content-type-options", "x-frame-options", "x-xss-protection", "referrer-policy", "retry-after"];
const page = readFileSync(new URL("../../../../src/dashboard/templates/dashboard.html", import.meta.url), "utf-8")
  .replace("__DASHBOARD_SCRIPT__", () => readFileSync(new URL("../../../../src/dashboard/templates/dashboard.js", import.meta.url), "utf-8"));

function parse(raw: Buffer) {
  if (raw.length === 0) return null;
  const split = raw.indexOf("\r\n\r\n");
  const [status, ...lines] = raw.subarray(0, split).toString("latin1").split("\r\n");
  const headers: Record<string, string> = {};
  let chunked = false;
  for (const line of lines) {
    const colon = line.indexOf(":");
    const name = line.slice(0, colon).toLowerCase();
    const value = line.slice(colon + 1).trim();
    if (name === "transfer-encoding" && value === "chunked") chunked = true;
    if (KEPT.includes(name)) headers[name] = name in headers ? `${headers[name]}, ${value}` : value;
  }
  let body = raw.subarray(split + 4);
  if (chunked) {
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
  let text = body.toString("utf-8");
  if (text === page) text = "<the page>";
  text = text
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>")
    .replace(/"uptime":[0-9.e+-]+/g, "\"uptime\":<n>")
    .replace(/"(startTime|cumulativeUptimeMs|firstBootTs|lastActivityTs)":[0-9.e+-]+/g, "\"$1\":<n>");
  return { status: Number(status!.split(" ")[1]), headers, body: text };
}

const recorded = [];
for (const [index, { name, setup, steps }] of servers.entries()) {
  const s = setup as Setup;
  setInstanceIdentityStore(identities[s.identity] as never);
  const credential = join(root, `${index}.operator.json`);
  const server = new DashboardServer(
    0, new MetricsCollector(), () => undefined, () => false, [], "127.0.0.1", [], credential, s.token ? TOKEN : undefined,
  );
  if (s.config) server.registerExtendedServices({ configSnapshot: () => s.config as Record<string, unknown> });
  if (s.webhookRate) server.setDaemonContext({ webhookRateLimit: s.webhookRate, webhookSecret: "the-hook-secret" });
  if (s.updater) {
    server.setDaemonContext({ autoUpdater: { requestImmediateCheck: async () => ({ currentVersion: "1.0.0", latestVersion: "1.0.1", available: true }) } as never });
  }
  await server.start();
  const port = (server as unknown as { boundPort: number }).boundPort;
  const operator = JSON.parse(readFileSync(credential, "utf-8")).token as string;
  const fill = (text: string) => text.replaceAll("{PORT}", String(port)).replaceAll("{OPERATOR}", operator);
  const answers: unknown[] = [];
  const known = new Map<string, number>();
  const sets: string[] = [];
  const shared = (headers: Headers) => {
    const text = JSON.stringify(headers);
    const at = sets.indexOf(text);
    return at < 0 ? sets.push(text) - 1 : at;
  };
  const taken = [];
  for (const step of steps as Record<string, unknown>[]) {
    if ("advance" in step) { clock += step.advance as number; taken.push(step); continue; }
    const { method, path, headers, body, silent } = step as ReturnType<typeof request>;
    const payload = body === undefined ? Buffer.alloc(0) : Buffer.from(body);
    const head = [`${method} ${path} HTTP/1.1`, ...headers.map(([k, v]) => `${k}: ${fill(v)}`),
      ...(body === undefined ? [] : [`Content-Length: ${payload.length}`]), "Connection: close", "", ""].join("\r\n");
    const answer = parse(await ask(port, Buffer.concat([Buffer.from(head, "latin1"), payload]), !!silent));
    const key = JSON.stringify(answer);
    let at = known.get(key);
    if (at === undefined) { at = answers.push(answer) - 1; known.set(key, at); }
    taken.push({ ...step, headers: shared(headers), answer: at });
  }
  await server.stop();
  recorded.push({ name, setup: s, headerSets: sets.map((text) => JSON.parse(text)), steps: taken, answers });
}
writeFileSync(out, JSON.stringify({
  clock: Date.parse("2026-03-04T05:06:07.000Z"), token: TOKEN, servers: recorded,
}));
process.exit(0);

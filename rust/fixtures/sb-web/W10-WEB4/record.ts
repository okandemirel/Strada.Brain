// Records the original's WebSocket dashboard and Prometheus exporter: the bytes a raw client gets,
// what is logged, and the metrics text after scripted updates. The fixture holds the scripts too,
// so the replay runs the same steps.
//
// It listens on loopback, so it is not run through `record.mjs`, which refuses that. It cuts the
// network off but for 127.0.0.1 itself. Run it from the repository root with a scrubbed
// environment:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEB4/record.ts rust/fixtures/sb-web/W10-WEB4/cases.json
import dns from "node:dns";
import net from "node:net";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createHash } from "node:crypto";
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
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-web4-")));
process.chdir(root);

const src = `${repository}/src`;
const { createLogger, getLogger } = await import(`${src}/utils/logger.js`);
createLogger("debug", join(root, "record.log"));
const logger = getLogger() as any;
logger.silent = true;
let logs: unknown[] = [];
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: unknown) => {
    logs.push(meta === undefined ? [level, message] : [level, message, meta]);
  };
}
const takeLogs = () => {
  const taken = logs;
  logs = [];
  return taken;
};

// The clock and the two intervals are the script's: nothing fires on its own.
const realNow = Date.now;
let clock = 1_800_000_000_000;
Date.now = () => clock;
const realSetInterval = globalThis.setInterval;
const intervals = new Map<number, () => void>();
let capture = false;
globalThis.setInterval = ((callback: () => void, ms: number, ...rest: any[]) => {
  if (capture && (ms === 1000 || ms === 30000)) {
    intervals.set(ms, callback);
    return realSetInterval(() => {}, 1 << 30);
  }
  return realSetInterval(callback, ms, ...rest);
}) as never;

const { WebSocketDashboardServer, splitAllowedOrigins } = await import(`${src}/dashboard/websocket-server.js`);
const { PrometheusMetrics } = await import(`${src}/dashboard/prometheus.js`);
const { MetricsCollector } = await import(`${src}/dashboard/metrics.js`);

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
async function until(what: string, done: () => boolean) {
  const start = realNow();
  while (!done()) {
    if (realNow() - start > 60_000) throw new Error(`timed out waiting for ${what}`);
    await sleep(2);
  }
}

/** A masked client frame; `first` is the whole first byte. */
function frame(first: number, payload: Buffer, mask = true): Buffer {
  const length = payload.length;
  const bit = mask ? 0x80 : 0;
  let head: Buffer;
  if (length < 126) head = Buffer.from([first, bit | length]);
  else if (length < 65536) head = Buffer.from([first, bit | 126, length >> 8, length & 255]);
  else {
    head = Buffer.alloc(10);
    head[0] = first;
    head[1] = bit | 127;
    head.writeBigUInt64BE(BigInt(length), 2);
  }
  if (!mask) return Buffer.concat([head, payload]);
  const key = Buffer.from([1, 2, 3, 4]);
  const body = Buffer.from(payload);
  for (let i = 0; i < body.length; i++) body[i]! ^= key[i & 3]!;
  return Buffer.concat([head, key, body]);
}

/** The frames, times and client ids are the run's. */
const stable = (text: string) =>
  text.replace(/"timestamp":1800\d{9}\}$/, '"timestamp":"T"}').replace(/"uptime":\d+/, '"uptime":"U"');

class Client {
  buffer = Buffer.alloc(0);
  got: string[] = [];
  upgraded = false;
  ended = false;
  pongs = 0;
  socket: net.Socket;
  constructor(port: number) {
    this.socket = net.connect({ port, host: "127.0.0.1" });
    this.socket.on("data", (chunk) => {
      this.buffer = Buffer.concat([this.buffer, chunk]);
      this.parse();
    });
    this.socket.on("end", () => this.finish("eof"));
    this.socket.on("error", () => this.finish("eof"));
  }
  finish(what: string) {
    if (!this.ended) {
      this.ended = true;
      this.got.push(what);
      this.socket.end();
    }
  }
  parse() {
    if (!this.upgraded) {
      const end = this.buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      let head = this.buffer.subarray(0, end + 4).toString("latin1").replace(/Date: [^\r]*/, "Date: D");
      this.buffer = this.buffer.subarray(end + 4);
      if (!head.startsWith("HTTP/1.1 101")) {
        this.got.push(`head:${head}`);
        return;
      }
      this.got.push(`head:${head}`);
      this.upgraded = true;
    }
    for (;;) {
      if (this.buffer.length < 2) return;
      const opcode = this.buffer[0]! & 0x0f;
      let length = this.buffer[1]! & 0x7f;
      let at = 2;
      if (length === 126) {
        if (this.buffer.length < 4) return;
        length = this.buffer.readUInt16BE(2);
        at = 4;
      } else if (length === 127) {
        if (this.buffer.length < 10) return;
        length = Number(this.buffer.readBigUInt64BE(2));
        at = 10;
      }
      if (this.buffer.length < at + length) return;
      const payload = this.buffer.subarray(at, at + length);
      this.buffer = this.buffer.subarray(at + length);
      if (opcode === 1) this.got.push(`text:${stable(payload.toString())}`);
      else if (opcode === 8) {
        this.got.push(`close:${payload.length >= 2 ? payload.readUInt16BE(0) : ""}:${payload.subarray(2).toString()}`);
        this.socket.write(frame(0x88, Buffer.from(payload)));
      } else if (opcode === 10) this.pongs++;
      else this.got.push(`op${opcode}:${payload.toString("hex")}`);
    }
  }
}

/** One plain request on its own connection, read to the end of the connection. */
async function exchange(port: number, request: string) {
  const chunks: Buffer[] = [];
  let ended = false;
  const socket = net.connect({ port, host: "127.0.0.1" });
  socket.on("data", (chunk) => chunks.push(chunk));
  socket.on("close", () => (ended = true));
  socket.on("error", () => {});
  socket.write(request.replaceAll("{port}", String(port)));
  await until(`the end of ${JSON.stringify(request)}`, () => ended);
  return Buffer.concat(chunks).toString("utf8").replace(/Date: [^\r]*/g, "Date: D");
}

const get = (path: string, host = "127.0.0.1", extra = "") =>
  `GET ${path} HTTP/1.1\r\nHost: ${host}\r\n${extra}Connection: close\r\n\r\n`;

// ---- the WebSocket dashboard ---------------------------------------------------------------------

type Step = Record<string, any>;

function handler(kind: string) {
  const calls: unknown[] = [];
  return (command: string, data: unknown) => {
    logs.push(["handler", command, data === undefined ? "undefined" : data]);
    switch (kind) {
      case "echo": return data;
      case "async": return Promise.resolve({ result: "success", of: data ?? null });
      case "undefined": return undefined;
      case "throw": throw new Error("boom \u{1F600}");
      case "reject": return Promise.reject(new Error(""));
      default: throw "a bare string";
    }
  };
}

function collect(metrics: any, step: Step) {
  const [name, ...args] = step.call;
  // Non-finite numbers do not survive JSON.
  metrics[name](...args.map((a: unknown) => (a === "Infinity" ? Infinity : a === "-Infinity" ? -Infinity : a === "NaN" ? NaN : a)));
}

async function webSocketRun(run: Step) {
  logs = [];
  intervals.clear();
  const metrics = new MetricsCollector();
  let memory = run.memory;
  let plugins = run.plugins;
  const options: Step = { port: 0, bindHost: "127.0.0.1", metrics, getMemoryStats: () => memory, allowedHosts: [], ...run.options };
  if (run.plugins !== undefined) options.getPluginsStats = () => plugins;
  const server = new WebSocketDashboardServer(options as never) as any;
  for (const [name, kind] of run.commands ?? []) server.registerCommandHandler(name, handler(kind));
  capture = true;
  await server.start();
  capture = false;
  // The server's own sockets: it sees one end a round trip after the client does.
  const sockets = new Set<net.Socket>();
  server.httpServer.on("connection", (socket: net.Socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });
  const port = server.httpServer.address().port;
  const fill = (text: string) => text.replaceAll("{port}", String(port)).replaceAll("{port+1}", String(port + 1));
  const results: unknown[] = [{ logs: takeLogs() }];
  const clients = new Map<string, Client>();
  const marks = new Map<string, number>();
  const fresh = () => {
    const seen: Record<string, string[]> = {};
    for (const [name, client] of clients) {
      const from = marks.get(name) ?? 0;
      if (client.got.length > from) seen[name] = client.got.slice(from);
      marks.set(name, client.got.length);
    }
    return seen;
  };
  const barrier = async (client: Client) => {
    if (client.ended || !client.upgraded) return;
    const before = client.pongs;
    client.socket.write(frame(0x89, Buffer.alloc(0)));
    await until("a pong", () => client.pongs > before || client.ended || client.got.some((g) => g.startsWith("close:")));
  };
  const counts = () => [server.getClientCount(), server.getAuthenticatedClientCount()];
  for (const step of run.steps as Step[]) {
    const result: Step = {};
    if (step.connect) {
      const client = new Client(port);
      clients.set(step.connect, client);
      const headers: [string, string][] = [
        ["Host", step.host ?? "127.0.0.1:{port}"],
        ["Upgrade", "websocket"],
        ["Connection", "Upgrade"],
        ["Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="],
        ["Sec-WebSocket-Version", "13"],
        ...(step.headers ?? []),
      ].filter(([name]) => !(step.omit ?? []).includes(name)) as [string, string][];
      client.socket.write(
        `${step.method ?? "GET"} ${step.path ?? "/ws"} HTTP/1.1\r\n${headers.map(([k, v]) => `${k}: ${fill(v)}\r\n`).join("")}\r\n`,
      );
      await until("the handshake", () => client.ended || (client.upgraded ? client.got.length >= 2 : client.got.length >= 1));
      if (!client.upgraded) await until("the refusal", () => client.ended);
    } else if (step.send !== undefined || step.hex !== undefined || step.raw !== undefined) {
      const client = clients.get(step.c)!;
      const from = client.got.length;
      if (step.send !== undefined) client.socket.write(frame(0x81, Buffer.from(step.send)));
      else if (step.hex !== undefined) client.socket.write(frame(step.first ?? 0x82, Buffer.from(step.hex, "hex")));
      else client.socket.write(Buffer.from(step.raw, "hex"));
      const expect = step.expect ?? 1;
      await until(`${expect} frames for ${JSON.stringify(step)}`, () => client.got.length >= from + expect);
      await barrier(client);
    } else if (step.http !== undefined) {
      result.response = await exchange(port, step.http);
      const body = result.response.slice(result.response.indexOf("\r\n\r\n") + 4);
      if (body.includes("<!DOCTYPE html>")) {
        result.sha = createHash("sha256").update(body).digest("hex");
        result.bootstrap = body.split("\n").filter((line: string) => line.startsWith("const BOOTSTRAP_"));
        delete result.response;
      }
    } else if (step.push) {
      intervals.get(1000)!();
      for (const client of clients.values()) await barrier(client);
    } else if (step.beat) {
      intervals.get(30000)!();
      for (const client of clients.values()) await barrier(client);
      // A client the server closed is seen to its end here, not in whichever step that falls.
      await until("the closed clients to end", () => [...clients.values()].every((c) => c.ended || !c.got.some((g) => g.startsWith("close:"))));
    } else if (step.advance !== undefined) {
      clock += step.advance;
    } else if (step.broadcast) {
      server[step.authenticated ? "broadcastAuthenticated" : "broadcast"](step.broadcast);
      for (const client of clients.values()) await barrier(client);
    } else if (step.register) {
      server.registerCommandHandler(step.register[0], handler(step.register[1]));
    } else if (step.unregister) {
      server.unregisterCommandHandler(step.unregister);
    } else if (step.budget !== undefined) {
      server.setGetBudgetSnapshot(() => (step.budget === "undefined" ? undefined : step.budget));
    } else if (step.call) {
      collect(metrics, step);
    } else if (step.memory !== undefined) {
      memory = step.memory;
    } else if (step.plugins !== undefined) {
      plugins = step.plugins === "undefined" ? undefined : step.plugins;
    } else if (step.close) {
      const client = clients.get(step.close)!;
      client.socket.write(frame(0x88, Buffer.from([0x03, 0xe8])));
      await until("the close", () => client.ended);
    } else if (step.drop) {
      clients.get(step.drop)!.socket.destroy();
      clients.get(step.drop)!.ended = true;
    } else if (step.stop) {
      await server.stop();
      await until("every client to end", () => [...clients.values()].every((c) => c.ended));
    }
    if (step.drop || step.close || step.settle) {
      await until("the server to see it", () => server.getClientCount() === (step.left ?? server.getClientCount()));
    }
    if (!step.stop) {
      await until("the server's sockets to close", () => sockets.size <= [...clients.values()].filter((c) => !c.ended).length);
    }
    await sleep(step.drop ? 30 : 0);
    result.got = fresh();
    result.counts = counts();
    result.logs = takeLogs();
    results.push(result);
  }
  await server.stop();
  for (const client of clients.values()) client.socket.destroy();
  await sleep(20);
  takeLogs();
  return { ...run, results };
}

// ---- the exporter ---------------------------------------------------------------------------------

async function exporterRun(run: Step) {
  logs = [];
  const metrics = new MetricsCollector();
  let plugins = run.plugins;
  let failing: string | undefined;
  const exporter = new PrometheusMetrics(
    0,
    metrics,
    () => {
      if (failing !== undefined) throw new Error(failing);
      return { totalEntries: 3, hasAnalysisCache: false };
    },
    run.plugins === undefined ? undefined : () => plugins,
    "127.0.0.1",
    run.allowedHosts ?? [],
  ) as any;
  await exporter.start();
  const port = exporter.server.address().port;
  takeLogs();
  const results: unknown[] = [];
  for (const step of run.steps as Step[]) {
    const result: Step = {};
    if (step.call) collect(metrics, step);
    else if (step.record) {
      try {
        collect(exporter, { call: step.record });
      } catch (error) {
        result.error = (error as Error).message;
      }
    } else if (step.plugins !== undefined) plugins = step.plugins === "undefined" ? undefined : step.plugins;
    else if (step.fail !== undefined) failing = step.fail === false ? undefined : step.fail;
    else if (step.scrape) {
      try {
        result.text = await exporter.getMetrics();
      } catch (error) {
        result.error = (error as Error).message;
      }
    } else if (step.http !== undefined) {
      result.response = await exchange(port, step.http);
    } else if (step.stop) await exporter.stop();
    result.logs = takeLogs();
    results.push(result);
  }
  await exporter.stop();
  return { ...run, results };
}

// ---- the scripts ----------------------------------------------------------------------------------

const msg = (type: unknown, payload?: unknown, id?: unknown) => JSON.stringify({ type, payload, id });
const auth = (token: unknown) => msg("auth", { token });
const command = (c: unknown, data?: unknown, id?: unknown) => msg("command", { command: c, data }, id);
const open = (c: string, extra: Step = {}) => ({ connect: c, ...extra });
const send = (c: string, text: string, expect = 1) => ({ c, send: text, expect });
const origin = (value: string, extra: Step = {}) => ({ headers: [["Origin", value]], ...extra });

const webSocket: Step[] = [
  {
    name: "read only",
    options: {},
    memory: { totalEntries: 100, hasAnalysisCache: true, totalSizeBytes: 12.5, extra: { a: [1] } },
    plugins: { loaded: 5, directories: ["./plugins"] },
    commands: [["clear_cache", "echo"]],
    steps: [
      { http: get("/") },
      { http: get("/health") },
      open("a"),
      { http: get("/health") },
      { push: true },
      send("a", auth("anything")),
      send("a", msg("auth")),
      send("a", '{"type":"auth","payload":5}'),
      send("a", '{"type":"ping"}'),
      send("a", '{"type":"pong"}', 0),
      send("a", command("clear_cache")),
      send("a", "not json"),
      send("a", ""),
      send("a", "null"),
      send("a", "7"),
      send("a", '"text"'),
      send("a", "true"),
      send("a", "[]"),
      send("a", "{}"),
      send("a", '{"type":null}'),
      send("a", '{"type":1e21}'),
      send("a", '{"type":-0}'),
      send("a", '{"type":false}'),
      send("a", '{"type":{}}'),
      send("a", '{"type":{"toString":1}}'),
      send("a", '{"type":{"valueOf":1}}'),
      send("a", '{"type":[1,[null,"a"],{}]}'),
      send("a", '{"type":[{"toString":null}]}'),
      send("a", '{"type":"auth_success"}'),
      send("a", '{"type":"__proto__"}'),
      send("a", '{"type":"\\ud800x"}'),
      { c: "a", hex: "7b2274797065223a2270696e67227d" },
      { c: "a", hex: "7b2274797065223a22ff227d" },
      { c: "a", hex: "efbbbf7b2274797065223a2270696e67227d" },
      { call: ["recordMessage"] },
      { call: ["recordTokenUsage", 10, 4, "openai"] },
      { call: ["recordToolCall", "file_read", 5, true] },
      { call: ["recordToolCall", "7", 5, false, "bad"] },
      { call: ["recordToolCall", "__proto__", 5, false, "key sk-ant-" + "api03-abcdefghijklmnopqrstuvwxyz012345"] },
      { call: ["setActiveSessions", 2] },
      { push: true },
      { memory: null },
      { plugins: "undefined" },
      { budget: { daily: { used: 1.5 } } },
      { push: true },
      { budget: "undefined" },
      { push: true },
      { close: "a", left: 0 },
      { push: true },
      { stop: true },
    ],
  },
  {
    name: "commands",
    options: { authToken: "  secret-token  " },
    commands: [
      ["zeta", "echo"],
      ["async_cmd", "async"],
      ["nothing", "undefined"],
      ["fails", "throw"],
      ["rejects", "reject"],
      ["bare", "bare"],
      ["$&$$$'$`$1", "echo"],
      ["</script>\u2028", "echo"],
      ["\u{1F600}", "echo"],
      ["\ufffd", "echo"],
      ["5", "echo"],
    ],
    steps: [
      { http: get("/") },
      open("a"),
      open("b"),
      { push: true },
      { broadcast: { type: "notification", payload: { message: "Test broadcast" } } },
      { broadcast: { type: "vault:update", id: "v", payload: { vaultId: "v1" } }, authenticated: true },
      send("a", command("zeta", 1, "c0")),
      send("a", auth("wrong-token")),
      send("a", auth("secret-token")),
      { push: true },
      { broadcast: { type: "vault:update", payload: { vaultId: "v1" } }, authenticated: true },
      send("a", command("zeta", { foo: "bar", n: [1.5, null] }, "cmd-1")),
      send("a", command("async_cmd", { foo: "bar" }, 7)),
      send("a", command("async_cmd", undefined, { nested: [null] })),
      send("a", command("nothing", undefined, null)),
      send("a", command("zeta")),
      send("a", command("fails", null, "f")),
      send("a", command("rejects", 0, "r")),
      send("a", command("bare", "", "s")),
      send("a", command("$&$$$'$`$1", "ok")),
      send("a", command("unknown_command", 1, "u")),
      send("a", command("constructor")),
      send("a", command(5, 1, "n")),
      send("a", command(true)),
      send("a", command({ a: 1 }, 1, "o")),
      send("a", command([1, [2, 3]])),
      send("a", command("")),
      send("a", command(0)),
      send("a", command(null)),
      send("a", command(false)),
      send("a", '{"type":"command","id":"p"}'),
      send("a", '{"type":"command","payload":null,"id":"p"}'),
      send("a", '{"type":"command","payload":"zeta","id":"p"}'),
      send("a", '{"type":"command","payload":0}'),
      send("a", '{"type":"command","payload":3}'),
      send("a", '{"type":"command","payload":[]}'),
      send("a", '{"type":"command","payload":{}}'),
      { unregister: "zeta" },
      send("a", command("zeta")),
      { register: ["zeta", "async"] },
      send("a", command("zeta")),
      send("b", command("zeta")),
      { http: get("/") },
      send("a", auth("nope")),
      send("a", command("5")),
      { drop: "b", left: 1 },
      { drop: "a", left: 0 },
    ],
  },
  {
    name: "tokens of every shape",
    options: { authToken: "ab\ufffd", maxAuthAttempts: 100 },
    steps: [
      open("a"),
      ...[
        '{"type":"auth"}',
        '{"type":"auth","payload":null}',
        '{"type":"auth","payload":"ab"}',
        '{"type":"auth","payload":{}}',
        '{"type":"auth","payload":{"token":null}}',
        '{"type":"auth","payload":{"token":""}}',
        '{"type":"auth","payload":{"token":5}}',
        '{"type":"auth","payload":{"token":true}}',
        '{"type":"auth","payload":{"token":false}}',
        '{"type":"auth","payload":{"token":0}}',
        '{"type":"auth","payload":{"token":{}}}',
        '{"type":"auth","payload":{"token":[]}}',
        '{"type":"auth","payload":{"token":{"length":0}}}',
        '{"type":"auth","payload":{"token":{"length":"5"}}}',
        '{"type":"auth","payload":{"token":{"length":null}}}',
        '{"type":"auth","payload":{"token":{"length":-4}}}',
        '{"type":"auth","payload":{"token":{"length":5,"0":97}}}',
        '{"type":"auth","payload":{"token":{"type":"Buffer"}}}',
        '{"type":"auth","payload":{"token":{"type":"Buffer","data":5}}}',
        '{"type":"auth","payload":{"token":{"type":"Other","data":[]}}}',
        '{"type":"auth","payload":{"token":{"valueOf":1}}}',
        '{"type":"auth","payload":{"token":{"valueOf":true}}}',
        '{"type":"auth","payload":{"token":{"valueOf":0}}}',
        '{"type":"auth","payload":{"token":{"valueOf":""}}}',
        '{"type":"auth","payload":{"token":{"valueOf":null,"length":0}}}',
        '{"type":"auth","payload":{"token":[97,98,239,191,189]}}',
        '{"type":"auth","payload":{"token":[353,"98",-17,447.9,"0xbd"]}}',
        '{"type":"auth","payload":{"token":{"length":5,"0":97,"1":98,"2":239,"3":191,"4":189}}}',
        '{"type":"auth","payload":{"token":{"length":5.9,"0":97,"1":98,"2":239,"3":191,"4":189}}}',
        '{"type":"auth","payload":{"token":{"type":"Buffer","data":[97,98,239,191,189]}}}',
        '{"type":"auth","payload":{"token":{"valueOf":"","length":5}}}',
        '{"type":"auth","payload":{"token":[[97],[98],["239"],[191],189]}}',
        '{"type":"auth","payload":{"token":["a",null,true,{},[1,2]]}}',
        '{"type":"auth","payload":{"token":[{"toString":1},98,239,191,189]}}',
        '{"type":"auth","payload":{"token":"ab\\ud800"}}',
        '{"type":"auth","payload":{"token":"ab\\ufffd"}}',
        '{"type":"auth","payload":{"token":"ab"}}',
        '{"type":"auth","payload":{"token":"abc"}}',
        '{"type":"auth","payload":{"token":{"length":100000}}}',
        '{"type":"auth","payload":{"token":{"length":1e12}}}',
        '{"type":"auth","payload":{"token":{"length":1e400}}}',
      ].map((text) => send("a", text)),
    ],
  },
  {
    name: "lockout",
    options: { authToken: "secret-token" },
    steps: [
      open("a"),
      open("b"),
      ...[1, 2, 3].map(() => send("a", auth("wrong"))),
      send("a", auth("secret-token")),
      ...[1, 2, 3, 4, 5].map(() => send("a", auth("wrong"))),
      send("a", auth("wrong")),
      send("b", auth("secret-token")),
      { advance: 1500 },
      send("b", auth("secret-token")),
      { advance: 300_000 },
      send("b", auth("wrong")),
      send("b", auth("secret-token")),
    ],
  },
  {
    name: "own limits",
    options: { authToken: "secret-token", maxAuthAttempts: 1, authLockoutMs: 2500 },
    steps: [open("a"), send("a", auth("x")), send("a", auth("secret-token")), { advance: 2501 }, send("a", auth("secret-token"))],
  },
  {
    name: "rate limit and heartbeat",
    options: {},
    steps: [
      open("a"),
      ...Array.from({ length: 118 }, () => send("a", '{"type":"pong"}', 0)),
      send("a", "junk"),
      send("a", '{"type":"ping"}'),
      send("a", '{"type":"ping"}'),
      send("a", "junk"),
      { advance: 59_999 },
      send("a", '{"type":"ping"}'),
      { advance: 1 },
      send("a", '{"type":"ping"}'),
      open("b"),
      { advance: 30_000 },
      { beat: true },
      send("b", '{"type":"pong"}', 0),
      { advance: 30_000 },
      { beat: true },
      { advance: 1 },
      { beat: true, settle: true, left: 1 },
      { advance: 60_000 },
      { beat: true, settle: true, left: 0 },
    ],
  },
  {
    name: "origins",
    options: { allowedOrigins: [" https://dash.example.com ", "myapp.local", "localhost", "LocalHost", "[::1]", "localhost:5173", "", "  ", "other.local:81", "\u212Aelvin"] },
    steps: [
      open("o0"),
      ...[
        "http://evil.com",
        "http://localhost:{port}",
        "http://127.0.0.1:{port}",
        "http://[::1]:{port}",
        "https://localhost:{port}",
        "http://localhost:{port+1}",
        "http://localhost",
        "http://localhost:5173",
        "https://dash.example.com",
        "https://dash.example.com:443",
        "http://dash.example.com:8080",
        "http://dash.example.com",
        "http://myapp.local",
        "https://myapp.local:9",
        "http://other.local:81",
        "http://other.local:82",
        "not-a-url",
        "null",
        "",
      ].map((value, i) => open(`o${i + 1}`, origin(value))),
      ...[
        "localhost",
        "[::1]:9",
        "dash.example.com",
        "myapp.local:1",
        "other.local:81",
        "other.local:80",
        "evil.com",
        "local host",
        "LocalHost",
      ].map((host, i) => open(`h${i}`, { host })),
      open("x1", { path: "/" }),
      open("x2", { path: "/ws?x=1" }),
      open("x3", { path: "/ws/" }),
      open("x4", { path: "/nope", method: "POST" }),
      open("x5", { path: "/nope", omit: ["Sec-WebSocket-Version"] }),
      open("x6", { path: "/nope", headers: [["Sec-WebSocket-Protocol", "a,,"]] }),
      open("x7", { headers: [["Sec-WebSocket-Protocol", "a,,"]] }),
      open("x8", { headers: [["Sec-WebSocket-Protocol", "one, two"], ["Origin", "http://evil.com"]] }),
      open("x9", { headers: [["Sec-WebSocket-Protocol", "one, two"]] }),
      open("x10", { omit: ["Sec-WebSocket-Version"], headers: [["Sec-WebSocket-Version", "8"], ["Sec-WebSocket-Origin", "http://evil.com"]] }),
      open("x11", { path: "/health", headers: [], host: "evil.com" }),
      { http: get("/", "evil.com") },
      { http: get("/health", "evil.com") },
      { http: get("/", "dash.example.com") },
      { http: get("/health?x", "myapp.local") },
      { http: get("/nope") },
      { http: get("/health") },
      { http: "POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi" },
      { http: "HEAD /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n" },
      { http: "GET /health HTTP/1.0\r\n\r\n" },
    ],
  },
  {
    name: "one bare host",
    options: { allowedOrigins: ["myapp.local"], allowedHosts: ["served.example"] },
    steps: [
      { http: get("/health", "served.example:9") },
      { http: get("/health", "myapp.local") },
      open("a", origin("http://myapp.local", { host: "served.example" })),
      open("b", origin("http://served.example")),
    ],
  },
  {
    name: "broken frames",
    options: {},
    steps: [
      ...[
        { first: 0xa1 },
        { first: 0xc1 },
        { first: 0x80 },
        { first: 0x83 },
        { first: 0x8b },
        { first: 0x09 },
        { first: 0x81, hex: "ff", code: true },
        { first: 0x88, hex: "03" },
        { first: 0x88, hex: "03e7" },
        { first: 0x88, hex: "03e8ff" },
        { first: 0x89, hex: "61".repeat(126) },
      ].flatMap((f, i) => [open(`c${i}`), { c: `c${i}`, first: f.first, hex: f.hex ?? "", expect: 2 }]),
      open("m"),
      { c: "m", raw: "810161", expect: 2 },
      open("f"),
      { c: "f", first: 0x01, hex: "7b22", expect: 0 },
      { c: "f", first: 0x81, hex: "61", expect: 2 },
      open("g"),
      { c: "g", first: 0x01, hex: "7b2274797065223a22", expect: 0 },
      { c: "g", first: 0x80, hex: "70696e67227d" },
      open("big"),
      { c: "big", raw: "81ff000000000010000101020304", expect: 2 },
      open("huge"),
      { c: "huge", raw: "81ff002000000000000001020304", expect: 2 },
      open("fine"),
      { c: "fine", send: '{"type":"ping"}' },
    ],
  },
  { name: "empty token", options: { authToken: "   " }, commands: [["clear_cache", "echo"]], steps: [{ http: get("/") }, open("a"), send("a", auth(""))] },
  { name: "no plugins getter", options: { authToken: "t" }, steps: [open("a"), send("a", auth("t")), { push: true }] },
];

const tools = (extra: string) => ["file_read", "file_write", "7", "12", "a\"b\\c\nd", "", "\u{1F600}", extra];
const scrape = { scrape: true };
const exporters: Step[] = [
  {
    name: "series",
    plugins: { loaded: 5, directories: ["./plugins"] },
    steps: [
      scrape,
      { call: ["recordMessage"] },
      { call: ["recordMessage"] },
      { call: ["recordTokenUsage", 100, 40, "openai"] },
      ...tools("shell").map((t, i) => ({ call: ["recordToolCall", t, [5, 250, 750, 1, 2500, 100000, 0.1, 61000][i], true] })),
      { call: ["recordToolCall", "shell", 30, false, "boom"] },
      { call: ["setActiveSessions", 3] },
      scrape,
      scrape,
      { call: ["recordToolCall", "file_write", 7, false, "EACCES"] },
      { call: ["recordToolCall", "file_read", 0.3, true] },
      { call: ["recordToolCall", "12", 0.2, false] },
      { plugins: { loaded: 0, directories: [] } },
      scrape,
      { record: ["recordLLMLatency", "claude", "claude-3-opus", 1500] },
      { record: ["recordLLMLatency", "claude", "claude-3-opus", 2000] },
      { record: ["recordLLMLatency", "openai", "gpt-4", 800] },
      { record: ["recordLLMLatency", "c", "a,provider:b", 100] },
      { record: ["recordLLMLatency", "b,provider:c", "a", 200000] },
      { record: ["recordMessageDuration", "success", 5000] },
      { record: ["recordMessageDuration", "error", 2000] },
      { record: ["recordMessageDuration", "success", 1e24] },
      { record: ["recordRequestDuration", "GET", 100] },
      { record: ["recordRequestDuration", "POST", -5] },
      { record: ["recordRequestDuration", "GET", 0.1] },
      { record: ["recordRequestDuration", "GET", 0.2] },
      { record: ["recordRequestDuration", "PUT", "NaN"] },
      { record: ["recordLLMLatency", "p", "m", "Infinity"] },
      { record: ["recordMessageDuration", "error", "-Infinity"] },
      { plugins: "undefined" },
      { call: ["setActiveSessions", "NaN"] },
      scrape,
      { call: ["setActiveSessions", "-Infinity"] },
      { plugins: { loaded: 1e21 } },
      scrape,
    ],
  },
  {
    name: "names every object has",
    steps: [
      { call: ["recordToolCall", "constructor", 1, true] },
      { call: ["recordToolCall", "__proto__", 1, true] },
      { call: ["recordToolCall", "toString", 1, false, "x"] },
      { call: ["recordToolCall", "valueOf", 1, true] },
      { call: ["recordToolCall", "plain", 1, true] },
      scrape,
      { call: ["recordToolCall", "constructor", 1, true] },
      scrape,
      { call: ["recordToolCall", "constructor", 1, false] },
      { call: ["recordToolCall", "__proto__", 1, false] },
      { call: ["recordToolCall", "toString", 1, true] },
      scrape,
      { call: ["recordToolCall", "constructor", 1, true] },
      { call: ["recordToolCall", "constructor", 1, false] },
      { call: ["recordToolCall", "__proto__", 1, true] },
      scrape,
    ],
  },
  {
    name: "numbers that go back or are not finite",
    steps: [
      { call: ["recordTokenUsage", 100, 0.1, "p"] },
      scrape,
      { call: ["recordTokenUsage", -40, 0.2, "p"] },
      scrape,
      { call: ["recordTokenUsage", 1, 0.3, "p"] },
      scrape,
      { call: ["recordToolCall", "t", "NaN", true] },
      { call: ["recordToolCall", "t", "Infinity", false] },
      { call: ["recordToolCall", "t", -1000, false] },
      scrape,
      { call: ["recordTokenUsage", 1, "Infinity", "p"] },
      { call: ["recordMessage"] },
      { call: ["recordToolCall", "u", 1, true] },
      scrape,
      scrape,
      { http: get("/metrics").replace("127.0.0.1", "127.0.0.1:{port}") },
    ],
  },
  {
    name: "a NaN count",
    steps: [{ call: ["recordTokenUsage", "NaN", 2, "p"] }, scrape, { call: ["recordTokenUsage", 5, 2, "p"] }, scrape],
  },
  {
    name: "requests",
    allowedHosts: ["scrape.example"],
    steps: [
      { http: get("/health") },
      { http: get("/") },
      { http: get("/unknown") },
      { http: get("/metrics?x=1") },
      { http: get("/health", "evil.com") },
      { http: get("/", "scrape.example:1") },
      { http: get("/health", "bad host") },
      { http: "GET /health HTTP/1.0\r\n\r\n" },
      { http: "POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi" },
      { http: "HEAD /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n" },
      // No upgrade listener: the request is answered as any other, and the connection goes on.
      { http: `GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n${get("/nope")}` },
      { http: `POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: h2c\r\nConnection: Upgrade\r\nContent-Length: 2\r\n\r\nhi${get("/nope")}` },
      { fail: "collector threw" },
      { http: get("/metrics") },
      { http: get("/health") },
      scrape,
      { fail: false },
      { http: "CONNECT a:1 HTTP/1.1\r\nHost: a\r\n\r\n" },
    ],
  },
];

async function startFailures() {
  const holder = net.createServer();
  await new Promise<void>((done) => holder.listen(0, "127.0.0.1", done));
  const port = (holder.address() as net.AddressInfo).port;
  const failures: Step = {};
  const uncaught: string[] = [];
  const on = (error: Error) => uncaught.push(error.message.replace(String(port), "{port}"));
  process.on("uncaughtException", on);
  const said = (promise: Promise<unknown>) => {
    const state = { settled: "pending" };
    promise.then(
      () => (state.settled = "resolved"),
      (error: Error) => (state.settled = error.message.replace(String(port), "{port}")),
    );
    return state;
  };
  for (const [name, at] of [["busy", port], ["out of range", 70000]] as const) {
    uncaught.length = 0;
    const exporter = new PrometheusMetrics(at, new MetricsCollector(), () => undefined, undefined, "127.0.0.1", []);
    const a = said(exporter.start());
    await until("the exporter's start", () => a.settled !== "pending");
    failures[`exporter ${name}`] = { settled: a.settled, uncaught: [...uncaught], logs: takeLogs() };
    const server = new WebSocketDashboardServer({ port: at, bindHost: "127.0.0.1", metrics: new MetricsCollector(), getMemoryStats: () => undefined, allowedHosts: [] }) as any;
    const b = said(server.start());
    await until("the dashboard's start", () => b.settled !== "pending" || uncaught.length > 0);
    await sleep(100);
    failures[`dashboard ${name}`] = { settled: b.settled, uncaught: [...uncaught], logs: takeLogs(), kept: server.httpServer !== null };
    await server.stop();
  }
  process.off("uncaughtException", on);
  holder.close();
  return failures;
}

const lists = [[" https://a.example ", "b.example", "localhost", "localhost:5173", ""], ["127.0.0.1", "::1", "[::1]", "LOCALHOST", "\ufeffx\u00a0", "://", "a://b"]];
const recorded = {
  split: lists.map((entries) => [entries, splitAllowedOrigins(entries)]),
  startFailures: await startFailures(),
  webSocket: [] as unknown[],
  exporters: [] as unknown[],
};
for (const run of webSocket) {
  process.stderr.write(`ws: ${run.name}\n`);
  recorded.webSocket.push(await webSocketRun(run));
}
for (const run of exporters) {
  process.stderr.write(`exporter: ${run.name}\n`);
  recorded.exporters.push(await exporterRun(run));
}
writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
process.exit(0);

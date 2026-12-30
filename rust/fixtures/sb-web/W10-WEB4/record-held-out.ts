// The independent check's recording: inputs of its own for both servers, and calls of `start`
// and `stop` made without waiting for one another. Same method as `record.ts`; run it from the
// repository root, then `escape-keys.ts` on the output:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEB4/record-held-out.ts rust/fixtures/sb-web/W10-WEB4/held-out.json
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
process.on("unhandledRejection", (e: any) => logs.push(["unhandledRejection", e?.message ?? String(e)]));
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
  mute = false;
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
        if (!this.mute) this.socket.write(frame(0x88, Buffer.from(payload)));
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

/** A text, or its parts: a string, or one and how often. */
const textOf = (text: any): string => (typeof text === "string" ? text : text.map((p: any) => (typeof p === "string" ? p : p[0].repeat(p[1]))).join(""));
const bytesOf = (frames: any[]) => Buffer.concat(frames.map(([first, text]) => frame(first, text.hex === undefined ? Buffer.from(textOf(text)) : Buffer.from(text.hex, "hex"))));
/** Several writes on one connection, a pause after each: what came back, and whether it ended. */
async function talk(port: number, parts: string[]) {
  const chunks: Buffer[] = [];
  let ended = false;
  const socket = net.connect({ port, host: "127.0.0.1" });
  socket.on("data", (chunk) => chunks.push(chunk));
  socket.on("end", () => (ended = true));
  socket.on("close", () => (ended = true));
  socket.on("error", () => {});
  for (const part of parts) {
    if (!socket.destroyed) {
      const text = part.replaceAll("{port}", String(port));
      if (text.endsWith("FIN")) socket.end(text.slice(0, -3));
      else socket.write(text);
    }
    await sleep(80);
  }
  await sleep(250);
  socket.destroy();
  return { text: Buffer.concat(chunks).toString("utf8").replace(/Date: [^\r]*/g, "Date: D"), ended };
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
  let port = server.httpServer.address().port;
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
      client.mute = step.mute === true;
      clients.set(step.connect, client);
      const headers: [string, string][] = [
        ["Host", step.host ?? "127.0.0.1:{port}"],
        ["Upgrade", "websocket"],
        ["Connection", "Upgrade"],
        ["Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="],
        ["Sec-WebSocket-Version", "13"],
        ...(step.headers ?? []),
      ].filter(([name]) => !(step.omit ?? []).includes(name)) as [string, string][];
      const early = bytesOf(step.early ?? []);
      const head = Buffer.from(
        `${step.method ?? "GET"} ${step.path ?? "/ws"} HTTP/1.1\r\n${headers.map(([k, v]) => `${k}: ${fill(v)}\r\n`).join("")}\r\n`,
        "latin1",
      );
      client.socket.write(Buffer.concat([head, early]));
      await until("the handshake", () => client.ended || (client.upgraded ? client.got.length >= (step.expect ?? 2) : client.got.length >= 1));
      if (!client.upgraded) await until("the refusal", () => client.ended);
    } else if (step.send !== undefined || step.hex !== undefined || step.raw !== undefined) {
      const client = clients.get(step.c)!;
      const from = client.got.length;
      if (step.send !== undefined) client.socket.write(frame(0x81, Buffer.from(textOf(step.send))));
      else if (step.hex !== undefined) client.socket.write(frame(step.first ?? 0x82, Buffer.from(step.hex, "hex")));
      else client.socket.write(Buffer.from(step.raw, "hex"));
      const expect = step.expect ?? 1;
      await until(`${expect} frames for ${JSON.stringify(step)}`, () => client.got.length >= from + expect);
      await barrier(client);
    } else if (step.frames) {
      const client = clients.get(step.c)!;
      const from = client.got.length;
      client.socket.write(bytesOf(step.frames));
      await until(`${step.expect} frames for ${JSON.stringify(step)}`, () => client.got.length >= from + step.expect);
      await sleep(step.wait ?? 0);
      await barrier(client);
    } else if (step.talk) {
      result.talk = await talk(port, step.talk);
    } else if (step.stopping) {
      let settled = false;
      const stopping = server.stop().then(() => (settled = true));
      await sleep(400);
      result.settled = settled;
      for (const client of clients.values()) client.socket.destroy(), (client.ended = true);
      await stopping;
    } else if (step.restart) {
      await server.stop();
      await until("every client to end", () => [...clients.values()].every((c) => c.ended));
      capture = true;
      await server.start();
      capture = false;
      server.httpServer.on("connection", (socket: net.Socket) => {
        sockets.add(socket);
        socket.on("close", () => sockets.delete(socket));
      });
      port = server.httpServer.address().port;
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
  let port = exporter.server.address().port;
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
    } else if (step.talk) result.talk = await talk(port, step.talk);
    else if (step.restart) {
      await exporter.stop();
      await exporter.start();
      port = exporter.server.address().port;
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

const H = "Host: 127.0.0.1\r\n";
const K = "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
const V = "Sec-WebSocket-Version: 13\r\n";
const U = "Upgrade: websocket\r\nConnection: Upgrade\r\n";
/** What either server is asked on a raw connection. */
const talks: string[][] = [
  [`GET /health HTTP/1.1\r\n${H}\r\n`, `GET /nope HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.1\r\n${H}\r\nGET /nope HTTP/1.1\r\n${H}\r\nGET /health HTTP/1.1\r\n${H}Connection: close\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost:\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: evil.com\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: evil.com\r\nHost: 127.0.0.1\r\n\r\n`],
  [`GET http://127.0.0.1/health HTTP/1.1\r\n${H}\r\n`],
  [`GET //health HTTP/1.1\r\n${H}\r\n`],
  [`GET /health/ HTTP/1.1\r\n${H}\r\n`],
  [`GET /health# HTTP/1.1\r\n${H}\r\n`],
  [`GET /HEALTH HTTP/1.1\r\n${H}\r\n`],
  [`GET /? HTTP/1.1\r\n${H}\r\n`],
  [`OPTIONS * HTTP/1.1\r\n${H}\r\n`],
  [`DELETE /health HTTP/1.1\r\n${H}\r\n`],
  [`BREW /health HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/2.0\r\n${H}\r\n`],
  [`GET /health\r\n${H}\r\n`],
  [`\r\n\r\nGET /health HTTP/1.1\r\n${H}\r\n`],
  [`GE`, `T /hea`, `lth HTTP/1.1\r\nHo`, `st: 127.0.0.1\r`, `\n\r\n`],
  [`GET /health HTTP/1.1\nHost: 127.0.0.1\n\n`],
  [`GET /health HTTP/1.1\r\n${H}bad header\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n${H}X: ${"a".repeat(17000)}\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n${H}Expect: 100-continue\r\nContent-Length: 2\r\n\r\n`, "hi"],
  [`GET /health HTTP/1.1\r\n${H}Expect: something\r\n\r\n`],
  [`POST /health HTTP/1.1\r\n${H}Transfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\nGET /nope HTTP/1.1\r\n${H}\r\n`],
  [`POST /health HTTP/1.1\r\n${H}Transfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n0\r\n\r\n`],
  [`POST /health HTTP/1.1\r\n${H}Content-Length: 5\r\n\r\n`, `hello`, `GET /nope HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.0\r\nConnection: keep-alive\r\n\r\n`, `GET /nope HTTP/1.0\r\n\r\n`],
  [`HEAD /nope HTTP/1.1\r\n${H}\r\n`, `HEAD /health HTTP/1.1\r\nHost: evil.com\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: evil.com\r\n\r\n`, `GET /health HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.1\r\n${H}Connection: Close\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n${H}Upgrade: websocket\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n${H}Upgrade: websocket\r\nConnection: keep-alive\r\n\r\n`],
  // Asks for another protocol.
  [`GET /health HTTP/1.1\r\n${H}Upgrade: h2c\r\nConnection: Upgrade\r\n\r\n`, `GET /nope HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.1\r\n${H}${U}\r\nGET /nope HTTP/1.1\r\n${H}\r\n`, `GET /health HTTP/1.1\r\n${H}\r\n`],
  [`POST /health HTTP/1.1\r\n${H}${U}Content-Length: 5\r\n\r\nhe`, `lloGET /nope HTTP/1.1\r\n${H}\r\n`, `GET /health HTTP/1.1\r\n${H}\r\n`],
  [`POST /health HTTP/1.1\r\n${H}${U}Transfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\nGET /nope HTTP/1.1\r\n${H}\r\n`, `GET /health HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.1\r\n${H}Upgrade: h2c\r\nConnection: Upgrade, close\r\n\r\n`],
  [`GET /health HTTP/1.0\r\n${U}\r\n`],
  [`GET /health HTTP/1.1\r\n${H}\r\nGET /health HTTP/1.1\r\n${H}${U}\r\n`],
  [`CONNECT 127.0.0.1:1 HTTP/1.1\r\n${H}\r\n`],
  [`GET /health HTTP/1.1\r\nHost: [::1]\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: [::1\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: 0x7f.1\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: user@127.0.0.1\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: localhost.\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: 10.1.2.3:99999\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: EXTRA.example:80\r\n\r\n`],
  [`GET /health HTTP/1.1\r\nHost: sub.extra.example\r\n\r\n`],
  [`GET /health HTTP/1.1\r\n${H}\r\n`, "FIN"],
  [`GET /health HTTP/1.1\r\n${H}\r\nFIN`],
  [`GET /health HTTP/1.1\r\n${H}FIN`],
  ["FIN"],
  [`POST /health HTTP/1.1\r\n${H}Content-Length: 5\r\n\r\nheFIN`],
  [`GET /health HTTP/1.1\r\n${H}${U}\r\nFIN`],
  [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}\r\n`, "FIN"],
  [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}\r\nFIN`],
];
const deep = (n: number, inner = "") => [["[", n], inner, ["]", n]];
const PING = '{"type":"ping"}';
const webSocket: Step[] = [
  { name: "raw requests", options: { allowedHosts: ["extra.example"] }, steps: talks.map((talk) => ({ talk })) },
  {
    name: "handshakes",
    options: { allowedOrigins: ["https://Dash.Example.com:8443/", "bare.example", "HTTP://localhost:3000", "http://"] },
    steps: [
      ...[
        [`GET /ws HTTP/1.1\r\n${H}${U}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${V}Sec-WebSocket-Key: short\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${V}${K}${K}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}Sec-WebSocket-Version: 12\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}Upgrade: h2c\r\nConnection: Upgrade\r\n${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}Upgrade: websocket, h2c\r\nConnection: Upgrade\r\n${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}Upgrade: websocket\r\nConnection: keep-alive\r\n${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}\r\n`],
        [`POST /ws HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
        [`HEAD /ws HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${U}${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\nHost: evil.com\r\n${U}${K}${V}\r\n`],
        [`GET /other HTTP/1.1\r\nHost: evil.com\r\n${U}${K}${V}\r\n`],
        [`GET /WS HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
        [`GET http://127.0.0.1/ws HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Origin: http://localhost:{port}\r\nOrigin: http://localhost:{port}\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Sec-WebSocket-Protocol: a\r\nSec-WebSocket-Protocol: b\r\nOrigin: http://evil.com\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Sec-WebSocket-Protocol:\r\nOrigin: http://evil.com\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Sec-WebSocket-Protocol: a b\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Sec-WebSocket-Protocol: a,a\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Sec-WebSocket-Protocol: \u00e9\r\n\r\n`],
        [`GET /ws HTTP/1.1\r\n${H}${U}${K}${V}Content-Length: 3\r\n\r\nabc`],
        [`GET /health HTTP/1.1\r\n${H}\r\nGET /nope HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
        [`GET /health HTTP/1.1\r\n${H}\r\n`, `GET /nope HTTP/1.1\r\n${H}${U}${K}${V}\r\n`],
      ].map((talk) => ({ talk })),
      open("p0", { headers: [["Sec-WebSocket-Extensions", "permessage-deflate; client_max_window_bits"]] }),
      open("p1", { headers: [["Sec-WebSocket-Extensions", "bad;;"]] }),
      open("p2", { headers: [["Sec-WebSocket-Protocol", " x ,\ty"]] }),
      open("p3", { omit: ["Upgrade", "Connection"], headers: [["uPGRADE", "WebSocket"], ["cONNECTION", "keep-alive, uPGRADE"]] }),
      open("p4", { headers: [["Content-Length", "0"]] }),
      open("p5", { early: [[0x81, PING], [0x81, "junk"]], expect: 4 }),
      ...[
        "https://dash.example.com:8443", "https://dash.example.com", "https://dash.example.com:8443/", "http://dash.example.com:8443",
        "http://bare.example:7", "http://sub.bare.example", "wss://bare.example", "http://LOCALHOST:{port}", "http://localhost:{port}/",
        "http://localhost:{port}/x", "http://user@localhost:{port}", "http://127.0.0.2:{port}", "http://0.0.0.0:{port}", "http://localhost.:{port}",
        "http://localhost:3000", "http://localhost:{port}, http://localhost:{port}", "file://", "http://", " ", "ws://127.0.0.1:{port}", "chrome-extension://abcdef",
      ].map((value, i) => open(`o${i}`, origin(value))),
      { http: get("/health", "dash.example.com:8443") },
      { http: get("/health", "bare.example") },
    ],
  },
  {
    name: "frames",
    options: { authToken: "\ufeff t\u00f6ken-\u{1F600} \n" },
    commands: [["echo", "echo"], ["late", "async"], ["fails", "throw"], ["b$&", "echo"], ["a$`", "echo"], ["B", "echo"], ["__BOOTSTRAP_COMMANDS__", "echo"]],
    steps: [
      { http: get("/") },
      open("a"),
      { c: "a", frames: [[0x81, PING], [0x82, PING], [0x81, "x"], [0x8a, "pong"], [0x81, '{"type":"pong"}'], [0x81, PING]], expect: 4 },
      { c: "a", frames: [[0x81, auth("t\u00f6ken-\u{1F600}")], [0x81, command("late", 1, "l")], [0x81, PING], [0x81, command("nope", 1, "n")], [0x81, PING]], expect: 5, wait: 30 },
      { c: "a", frames: [[0x81, command("echo", 1, 1)], [0x81, command("", 2, 2)], [0x81, command("late", 3, 3)], [0x81, PING]], expect: 4, wait: 30 },
      { c: "a", frames: [[0x01, '{"ty'], [0x89, "in between"], [0x00, 'pe":'], [0x00, ""], [0x80, '"ping"}']], expect: 1 },
      { c: "a", frames: [[0x01, { hex: "7b2274797065223a22e282" }], [0x80, { hex: "ac227d" }]], expect: 1 },
      { c: "a", frames: [[0x81, ""], [0x82, ""], [0x89, "p".repeat(125)]], expect: 2 },
      send("a", '\ufeff{"type":"ping"}'),
      send("a", ' \n\t{"type":"ping"}\r '),
      send("a", '{"type":"ping","type":"x"}'),
      send("a", '{"type":"x","type":"ping"}'),
      send("a", '{"type":"p\\u0069ng"}'),
      send("a", '{"type":["ping"]}'),
      send("a", '{"type":"Ping"}'),
      send("a", '{"type":"ping "}'),
      send("a", "{'type':'ping'}"),
      send("a", '{"type":"ping",}'),
      send("a", '{"type":01}'),
      send("a", '{"type":1e400}'),
      send("a", '{"type":-1e400}'),
      send("a", '{"type":123456789012345678901234567890}'),
      send("a", '{"type":0.1e-6}'),
      send("a", '{"type":"a\nb"}'),
      send("a", '{"type":"a\\u0000\\u2028\\"<b>\u007f"}'),
      send("a", '{"type":[]}'),
      send("a", '{"type":[[],[null],[[1,2],"x"]]}'),
      send("a", '{"type":{"__proto__":{"toString":1}}}'),
      send("a", '{"__proto__":{"type":"ping"}}'),
      send("a", '{"type":"metrics"}'),
      send("a", '{"type":"ping","id":"mine","timestamp":1}'),
      send("a", command("echo", { b: 1, 2: 1, 1: 1, a: [1.0, -0, 1e21, 1e-7] }, { z: 1, 1: "x" })),
      send("a", '{"type":"command","id":5,"id":6,"payload":{"command":"echo","data":{"x":1,"x":2}}}'),
      send("a", '{"type":"command","id":"\\udc00","payload":{"command":"\\ud800"}}'),
      send("a", '{"type":"command","payload":{"command":"b$&","data":"\\u2029"}}'),
      send("a", '{"type":"command","payload":{"command":["echo"]}}'),
      send("a", '{"type":"command","payload":{"command":-0}}'),
      send("a", '{"type":"command","payload":{"command":1e-7}}'),
      send("a", '{"type":"command","payload":[{"command":"echo"}]}'),
      send("a", '{"type":"command","payload":{"command":{"toString":1}},"id":"t"}', 0),
      send("a", '{"type":"command","payload":{"command":[{"toString":1}]}}', 0),
      send("a", command("fails", 1, null)),
      { unregister: "never" },
      { broadcast: { type: "notification", timestamp: 5, id: 0, payload: null } },
      { broadcast: { type: "vault:update" }, authenticated: true },
      { budget: null },
      { push: true },
      { budget: 0 },
      { push: true },
      { budget: false },
      { push: true },
      { c: "a", frames: [[0x81, PING], [0x81, PING], [0x83, ""], [0x81, PING]], expect: 4 },
      { http: get("/health") },
    ],
  },
  {
    name: "an async throw order",
    options: { authToken: "t" },
    commands: [["throws", "throw"], ["undef", "undefined"], ["echo", "echo"], ["async", "async"], ["rejects", "reject"]],
    steps: [
      open("a"),
      { c: "a", frames: [[0x81, auth("t")], [0x81, command("async", 1, 1)], [0x81, command("rejects", 1, 2)], [0x81, command("echo", 1, 3)]], expect: 4, wait: 30 },
      { c: "a", frames: [[0x81, command("throws", 1, 1)], [0x81, PING]], expect: 2, wait: 30 },
      { c: "a", frames: [[0x81, command("undef", 1, 1)], [0x81, command("throws", 1, 2)], [0x81, PING]], expect: 3, wait: 30 },
      { c: "a", frames: [[0x81, command("echo", 1, 1)], [0x88, { hex: "03e8" }]], expect: 2, settle: true, left: 0 },
    ],
  },
  {
    name: "deep and large",
    options: { authToken: "t", maxAuthAttempts: 1000 },
    commands: [["echo", "echo"]],
    steps: [
      open("a"),
      send("a", auth("t")),
      send("a", deep(1000)),
      send("a", deep(400000)),
      send("a", ['{"type":', ...deep(1000, "1"), "}"]),
      send("a", ['{"type":', ...deep(4000, "1"), "}"]),
      send("a", ['{"type":', ...deep(5500, "1"), "}"]),
      send("a", ['{"type":', ...deep(200000), "}"]),
      send("a", ['{"type":"auth","payload":{"token":[', ...deep(500, "116"), "]}}"]),
      send("a", ['{"type":"auth","payload":{"token":[', ...deep(4000, "116"), "]}}"]),
      send("a", ['{"type":"auth","payload":{"token":[', ...deep(200000, "116"), "]}}"]),
      send("a", ['{"type":"auth","payload":', ['{"a":', 100000], "1", ["}", 100000], "}"]),
      send("a", ['{"type":"command","payload":{"command":', ...deep(200000), "}}"], 0),
      send("a", ['{"type":"command","payload":{"command":"nope"},"id":', ...deep(3000, "1"), "}"]),
      send("a", ['{"type":"command","payload":{"command":"nope"},"id":', ['{"a":', 3000], "1", ["}", 3000], "}"]),
      send("a", ['{"type":"command","payload":{"command":0},"id":', ...deep(9000, "1"), "}"]),
      send("a", ['{"type":"', ["\u20ac", 22000], '"}']),
      { c: "a", frames: [[0x01, [[" ", 1024 * 1024 - 15]]], [0x80, PING]], expect: 1 },
      { c: "a", frames: [[0x01, [[" ", 1024 * 1024 - 14]]], [0x80, PING]], expect: 2 },
      open("b"),
      { c: "b", frames: [[0x81, [[" ", 1024 * 1024], "1"]]], expect: 2 },
    ],
  },
  {
    name: "more broken frames",
    options: {},
    steps: [
      ...[
        [0x91, ""], [0x88, { hex: "03ed" }], [0x88, { hex: "03ee" }], [0x88, { hex: "03f7" }], [0x88, { hex: "0bb8" }], [0x88, { hex: "1388" }], [0x88, { hex: "03ec" }], [0x88, { hex: "0000" }],
        [0x88, { hex: "0fa0c3a9" }], [0x88, ""], [0x08, ""], [0x0a, ""], [0x8f, ""], [0x87, ""], [0x00, ""], [0xf1, ""], [0x81, { hex: "eda080" }], [0x81, { hex: "f4908080" }], [0x81, { hex: "c080" }],
      ].flatMap((f, i) => [open(`c${i}`), { c: `c${i}`, frames: [[0x81, PING], f, [0x81, PING]], expect: 3 }]),
      open("u"),
      { c: "u", raw: "8100", expect: 2 },
      open("v"),
      { c: "v", frames: [[0x01, "a"], [0x02, "b"]], expect: 2 },
      open("w"),
      { c: "w", raw: "81fe00040102030400000000", expect: 1 },
      open("big8"),
      { c: "big8", raw: "88fe0080", expect: 2 },
    ],
  },
  {
    name: "lockout edges",
    options: { authToken: "0", maxAuthAttempts: 2, authLockoutMs: 1000 },
    steps: [
      open("a"),
      send("a", '{"type":"auth","payload":{"token":0}}'),
      send("a", '{"type":"auth","payload":{"token":[48]}}'),
      send("a", '{"type":"auth","payload":{"token":["48.9"]}}'),
      send("a", '{"type":"auth","payload":{"token":[" 0x30 "]}}'),
      send("a", '{"type":"auth","payload":{"token":["0b110000"]}}'),
      send("a", '{"type":"auth","payload":{"token":["0o60"]}}'),
      send("a", '{"type":"auth","payload":{"token":[-208]}}'),
      send("a", '{"type":"auth","payload":{"token":[4294967344]}}'),
      send("a", '{"type":"auth","payload":{"token":["4_8"]}}'),
      send("a", '{"type":"auth","payload":{"token":[[["48"]]]}}'),
      send("a", '{"type":"auth","payload":{"token":["Infinity"]}}'),
      send("a", '{"type":"auth","payload":{"token":"0"}}'),
      send("a", '{"type":"auth","payload":{"token":{"length":1.9,"0":"48"}}}'),
      send("a", '{"type":"auth","payload":{"token":{"length":0.5,"0":"48"}}}'),
      send("a", '{"type":"auth","payload":{"token":"0"}}'),
      send("a", '{"type":"auth","payload":{"token":{"length":1,"00":48,"0":{"valueOf":1}}}}'),
      send("a", '{"type":"auth","payload":{"token":"0"}}'),
      send("a", '{"type":"auth","payload":{"token":{"length":1,"0":{"toString":1}}}}'),
      send("a", '{"type":"auth","payload":{"token":{"length":1,"1":{"toString":1},"0":48}}}'),
      send("a", '{"type":"auth","payload":{"token":{"valueOf":[48],"length":1,"0":48}}}'),
      send("a", '{"type":"auth","payload":{"token":{"valueOf":false,"length":1,"0":48}}}'),
      send("a", '{"type":"auth","payload":{"token":{"type":"Buffer","data":[48],"length":null}}}'),
      send("a", '{"type":"auth","payload":{"token":"0"}}'),
      send("a", '{"type":"auth","payload":{"token":{"type":"Buffer","data":{"length":1,"0":48}}}}'),
      send("a", '{"type":"auth","payload":["0"]}'),
      send("a", auth("0")),
      send("a", auth("1")),
      send("a", auth("0")),
      { advance: 999 },
      send("a", auth("0")),
      { advance: 1 },
      send("a", auth("0")),
      { advance: 1 },
      send("a", auth("0")),
      open("b"),
      send("b", command("x")),
    ],
  },
  { name: "no attempts", options: { authToken: "t", maxAuthAttempts: 0 }, steps: [open("a"), send("a", auth("t")), send("a", auth("x")), send("a", auth("t"))] },
  { name: "a lockout of no time", options: { authToken: "t", maxAuthAttempts: 1, authLockoutMs: 0 }, steps: [open("a"), send("a", auth("x")), send("a", auth("t")), { advance: 1 }, send("a", auth("t"))] },
  {
    name: "rate limit by frames",
    options: { authToken: "t" },
    steps: [
      open("a"), open("b"),
      { c: "a", frames: Array.from({ length: 125 }, (_, i) => [i % 2 ? 0x81 : 0x82, i === 118 ? auth("t") : '{"type":"pong"}']), expect: 6 },
      send("b", PING),
      { push: true },
      { advance: 60_000 },
      { c: "a", frames: [[0x81, PING]], expect: 1 },
    ],
  },
  {
    name: "heartbeat of a silent client",
    options: { authToken: "t" },
    steps: [
      open("m", { mute: true }), open("n"),
      { beat: true },
      { advance: 60_000 },
      { beat: true },
      { advance: 1 },
      send("n", '{"type":"pong"}', 0),
      { beat: true },
      { http: get("/health") },
      { c: "m", frames: [[0x81, auth("t")], [0x81, PING], [0x81, "junk"]], expect: 0, wait: 60 },
      { beat: true },
      { broadcast: { type: "notification" } },
      { http: get("/health") },
      { stopping: true },
    ],
  },
  {
    name: "stop with an errored client",
    options: {},
    steps: [open("m", { mute: true }), { c: "m", frames: [[0x83, ""]], expect: 1, wait: 30 }, { http: get("/health") }, { stopping: true }],
  },
  {
    name: "stop and start again",
    options: { authToken: "t" },
    commands: [["echo", "echo"]],
    steps: [
      open("a"), open("b"),
      send("a", auth("t")),
      send("b", auth("wrong")),
      { restart: true },
      { http: get("/health") },
      open("c"),
      send("c", command("echo")),
      send("c", auth("t")),
      send("c", command("echo", 1)),
      { push: true },
      { http: get("/") },
      { stop: true },
      { restart: true },
      { http: get("/health") },
      { restart: true },
      open("d"),
      { stopping: true },
    ],
  },
];

const scrape = { scrape: true };
const exporters: Step[] = [
  { name: "raw requests", allowedHosts: ["extra.example"], steps: talks.map((talk) => ({ talk })) },
  {
    name: "labels",
    steps: [
      ...["a b", "\t", "\r", "\r\n", "\\", "\\n", "\\\\\"", "{}", "a=\"b\",", ",", ":", "a,tool:b", "\u0000", "\u00e9", "\u4e2d", "__proto__x", "-1", "01", "4294967294", "4294967295", "1.5", "status", "a:1,", "success"].flatMap((t, i) => [
        { call: ["recordToolCall", t, i, true] },
        ...(i % 3 ? [] : [{ call: ["recordToolCall", t, i * 100, false, "e"] }]),
      ]),
      scrape,
      scrape,
      { record: ["recordLLMLatency", "", "", 0] },
      { record: ["recordLLMLatency", "", "", "NaN"] },
      { record: ["recordLLMLatency", "le", "x\"\n\\", 100] },
      { record: ["recordRequestDuration", "", 1] },
      { record: ["recordRequestDuration", "__proto__", 1] },
      { record: ["recordRequestDuration", "10", 1] },
      { record: ["recordRequestDuration", "9", 1] },
      { record: ["recordMessageDuration", "success", 500] },
      { record: ["recordMessageDuration", "success", 500.0000001] },
      scrape,
    ],
  },
  {
    name: "numbers",
    plugins: { loaded: 0.1, directories: [] },
    steps: [
      scrape,
      ...[1, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000, 60000.00001, 0, -0.0001, 1e-9, 1e-320, 1e300, 1e308, 3.3333333333333335, 123456789.123].flatMap((n) => [
        { call: ["recordToolCall", "t", n, true] },
        { record: ["recordRequestDuration", "m", n] },
        { record: ["recordLLMLatency", "p", "m", n] },
        { record: ["recordMessageDuration", "error", n] },
      ]),
      scrape,
      { record: ["recordRequestDuration", "m", 1.7e308] },
      ...Array.from({ length: 1001 }, () => ({ record: ["recordRequestDuration", "inf", 1.7e308] })),
      { call: ["recordTokenUsage", 1e21, 1e-7, "p"] },
      { call: ["setActiveSessions", 1e21] },
      { plugins: { loaded: -0.5, directories: [] } },
      scrape,
      { call: ["recordTokenUsage", 1, 1e-7, "p"] },
      { call: ["setActiveSessions", 1.5e-7] },
      scrape,
      { call: ["recordTokenUsage", -2e21, 0.30000000000000004, "p"] },
      { call: ["setActiveSessions", "Infinity"] },
      scrape,
      { call: ["recordTokenUsage", 5e20, 9007199254740993, "p"] },
      { call: ["setActiveSessions", -0.0] },
      scrape,
      { call: ["recordTokenUsage", "-Infinity", 1, "p"] },
      scrape,
      { call: ["recordTokenUsage", 1, 1, "p"] },
      { call: ["recordMessage"] },
      scrape,
      { call: ["recordTokenUsage", "Infinity", 1, "p"] },
      { call: ["recordMessage"] },
      scrape,
      scrape,
    ],
  },
  {
    name: "across a failure and a restart",
    steps: [
      { call: ["recordMessage"] },
      { call: ["recordToolCall", "a", 5, false, "x"] },
      { fail: "" },
      scrape,
      { http: get("/metrics") },
      { talk: [`GET /metrics HTTP/1.1\r\n${H}\r\n`, `GET /health HTTP/1.1\r\n${H}\r\n`] },
      { talk: [`HEAD /metrics HTTP/1.1\r\n${H}\r\n`] },
      { fail: false },
      { call: ["recordMessage"] },
      { http: get("/metrics") },
      { restart: true },
      { call: ["recordMessage"] },
      { http: get("/metrics") },
      { http: `HEAD /metrics HTTP/1.1\r\n${H}Connection: close\r\n\r\n` },
      { http: `GET /metrics HTTP/1.0\r\n\r\n` },
      { http: `POST /metrics HTTP/1.1\r\n${H}Content-Length: 0\r\nConnection: close\r\n\r\n` },
      { http: get("/metrics/") },
      { stop: true },
      { stop: true },
      scrape,
      { restart: true },
      { http: get("/health") },
    ],
  },
];
/** Calls made one after the other without waiting: what settles, in which order, and what is logged. */
async function lifecycles() {
  const holder = net.createServer();
  await new Promise<void>((done) => holder.listen(0, "127.0.0.1", done));
  const busy = (holder.address() as net.AddressInfo).port;
  const hide = (text: string) => text.replaceAll(String(busy), "{busy}");
  const all: Step[] = [];
  const on = (error: Error) => logs.push(["uncaught", error.message]);
  process.on("uncaughtException", on);
  const scripts = ["start", "start start", "start stop", "start stop stop", "start stop start", "stop", "start wait start", "start wait stop stop", "start wait stop start", "start wait stop wait start wait stop", "start wait start wait stop wait start"];
  for (const kind of ["exporter", "dashboard"]) {
    for (const at of [0, "busy", 70000, "NaN", 1.5, -1, "Infinity"]) {
      for (const script of at === 0 || at === "busy" || at === 70000 ? scripts : ["start"]) {
        const port = at === "busy" ? busy : Number(at);
        logs = [];
        const metrics = new MetricsCollector();
        const server = kind === "exporter"
          ? new PrometheusMetrics(port, metrics, () => undefined, undefined, "127.0.0.1", [])
          : new WebSocketDashboardServer({ port, bindHost: "127.0.0.1", metrics, getMemoryStats: () => undefined, allowedHosts: [] }) as any;
        const settled: string[] = [];
        for (const [i, call] of script.split(" ").entries()) {
          if (call === "wait") await sleep(40);
          else (server as any)[call]().then(() => settled.push(`${i} ${call}`), (e: Error) => settled.push(hide(`${i} ${call}: ${e.message}`)));
        }
        await sleep(60);
        all.push({ kind, port: at, script, settled, logs: JSON.parse(hide(JSON.stringify(takeLogs()))) });
        await Promise.race([server.stop(), sleep(200)]);
      }
    }
  }
  process.off("uncaughtException", on);
  holder.close();
  return all;
}

const recorded = { webSocket: [] as unknown[], exporters: [] as unknown[], lifecycles: await lifecycles() };
for (const run of webSocket) { process.stderr.write(`ws: ${run.name}\n`); recorded.webSocket.push(await webSocketRun(run)); }
for (const run of exporters) { process.stderr.write(`exporter: ${run.name}\n`); recorded.exporters.push(await exporterRun(run)); }
writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
process.exit(0);

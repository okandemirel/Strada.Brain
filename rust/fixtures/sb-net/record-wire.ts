// Records the bytes the original puts on the wire, and what it makes of the answers, against
// servers on 127.0.0.1. `sb-net/tests/w2_net_wire.rs` runs the same cases on the port.
//
// It listens, so it is not run through `record.mjs`, which refuses that. It cuts the network off
// itself, down to the loopback, after its servers are up. Run with an empty environment:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/record-wire.ts rust/fixtures/sb-net/wire.json
//
// SB_SEED draws other random requests: `wire-heldout.json`. The certificates are made with
// `openssl` for the run and are not kept.
//
// With SB_EDGES=1 it runs the cases of `wire-edges.ts` instead: `wire-edges.json`.
import { execFileSync } from "node:child_process";
import dns from "node:dns";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import tls from "node:tls";
import { brotliCompressSync, deflateRawSync, deflateSync, gzipSync, zstdCompressSync } from "node:zlib";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { fence } from "../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

// ── Certificates, then this same script again with the root trusted ────────
if (!process.env.SB_WIRE_CERTS) {
  const dir = mkdtempSync(path.join(tmpdir(), "sb-net-wire-"));
  const openssl = (...args: string[]) => execFileSync("openssl", args, { cwd: dir, stdio: "pipe" });
  openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=sink root", "-keyout", "ca.key", "-out", "ca.pem",
    "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign");
  for (const [name, san] of [["sink", "DNS:sink.test,DNS:other.test,DNS:secure-proxy.test,IP:127.0.0.1"], ["wrong", "DNS:wrong.test"]]) {
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", `/CN=${name}`, "-keyout", `${name}.key`, "-out", `${name}.csr`);
    writeFileSync(path.join(dir, `${name}.ext`), `subjectAltName=${san}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n`);
    openssl("x509", "-req", "-in", `${name}.csr`, "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-out", `${name}.pem`, "-extfile", `${name}.ext`);
  }
  const { spawnSync } = await import("node:child_process");
  const run = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], {
    stdio: "inherit",
    env: { ...process.env, SB_WIRE_CERTS: dir, NODE_EXTRA_CA_CERTS: path.join(dir, "ca.pem") },
  });
  process.exit(run.status ?? 1);
}
const certs = process.env.SB_WIRE_CERTS;
const pem = (file: string) => readFileSync(path.join(certs, file));

const seed = Number(process.env.SB_SEED ?? 20261225);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;

// ── The servers ────────────────────────────────────────────────────────────
/** What a server does with each request in turn. */
export type Reply = { send?: string; close?: boolean };
export type Server = { kind: "http" | "https" | "wrong-name" | "connect" | "socks"; replies?: Reply[]; secure?: boolean };

function wholeRequest(buffer: Buffer): number | undefined {
  const head = buffer.indexOf("\r\n\r\n");
  if (head < 0) return undefined;
  const text = buffer.subarray(0, head).toString("latin1");
  const length = /\r\ncontent-length: *(\d+)/iu.exec(text);
  const end = head + 4 + (length ? Number(length[1]) : 0);
  return buffer.length >= end ? end : undefined;
}

type Running = { port: number; close: () => void };
function serve(name: string, spec: Server, seen: Array<[string, number, string]>, ports: () => Record<string, number>): Promise<Running> {
  let connections = 0;
  let served = 0;
  const open = new Set<net.Socket>();
  const note = (connection: number, bytes: Buffer) => seen.push([name, connection, bytes.toString("latin1")]);
  let closing = false;
  const onStream = (socket: net.Socket, connection: number) => {
    // A request cut short by the client is noted as far as it came.
    let waiting = spec.kind !== "socks";
    socket.on("close", () => {
      if (waiting && !closing && buffer.length > 0) note(connection, buffer);
    });
    let buffer = Buffer.alloc(0);
    let tunnelled = false;
    let greeted = 0;
    socket.on("error", () => undefined);
    const onData = (chunk: Buffer) => {
      buffer = Buffer.concat([buffer, chunk]);
      for (;;) {
        if (spec.kind === "socks" && !tunnelled) {
          // Greeting, then (with a password) the credentials, then the request.
          if (greeted === 0 && buffer.length >= 2 && buffer.length >= 2 + buffer[1]!) {
            const methods = buffer.subarray(2, 2 + buffer[1]!);
            note(connection, buffer.subarray(0, 2 + buffer[1]!));
            buffer = buffer.subarray(2 + methods.length);
            const reply = spec.replies?.[0]?.send;
            if (reply !== undefined) return void socket.write(Buffer.from(reply, "latin1"));
            const method = methods.includes(2) ? 2 : 0;
            socket.write(Buffer.from([5, method]));
            greeted = method === 2 ? 1 : 2;
            continue;
          }
          if (greeted === 1 && buffer.length >= 2) {
            const user = buffer[1]!;
            if (buffer.length < 3 + user) return;
            const end = 3 + user + buffer[2 + user]!;
            if (buffer.length < end) return;
            note(connection, buffer.subarray(0, end));
            buffer = buffer.subarray(end);
            socket.write(Buffer.from(spec.replies?.[1]?.send ?? "\x01\x00", "latin1"));
            greeted = 2;
            continue;
          }
          if (greeted === 2 && buffer.length >= 5) {
            const size = buffer[3] === 1 ? 10 : buffer[3] === 4 ? 22 : 7 + buffer[4]!;
            if (buffer.length < size) return;
            const request = buffer.subarray(0, size - 2);
            const port = buffer.readUInt16BE(size - 2);
            const to = Object.entries(ports()).find(([, p]) => p === port)?.[0] ?? String(port);
            note(connection, Buffer.concat([request, Buffer.from(`{${to}}`, "latin1")]));
            buffer = buffer.subarray(size);
            if (spec.replies?.[2]?.send !== undefined) return void socket.write(Buffer.from(spec.replies[2].send, "latin1"));
            tunnelled = true;
            socket.removeListener("data", onData);
            const upstream = net.connect(port, "127.0.0.1", () => {
              socket.write(Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 0]));
              if (buffer.length) upstream.write(buffer);
              socket.pipe(upstream).pipe(socket);
            });
            upstream.on("error", () => socket.destroy());
            open.add(upstream);
            return;
          }
          return;
        }
        const end = wholeRequest(buffer);
        if (end === undefined) return;
        const request = buffer.subarray(0, end);
        buffer = buffer.subarray(end);
        note(connection, request);
        const line = request.toString("latin1").split("\r\n")[0]!;
        const reply = spec.replies?.[served++];
        if (spec.kind === "connect" && line.startsWith("CONNECT ") && reply?.send === undefined) {
          waiting = false;
          const port = Number(line.split(" ")[1]!.split(":").pop());
          socket.removeListener("data", onData);
          const upstream = net.connect(port, "127.0.0.1", () => {
            socket.write("HTTP/1.1 200 Connection established\r\n\r\n");
            if (buffer.length) upstream.write(buffer);
            socket.pipe(upstream).pipe(socket);
          });
          upstream.on("error", () => socket.destroy());
          open.add(upstream);
          return;
        }
        waiting = reply !== undefined && !reply.close;
        if (reply === undefined) return void socket.destroy();
        if (reply.send !== undefined) socket.write(Buffer.from(reply.send, "latin1"));
        if (reply.close) return void socket.end();
      }
    };
    socket.on("data", onData);
  };
  const accept = (socket: net.Socket) => {
    open.add(socket);
    onStream(socket, ++connections);
  };
  const secure = spec.kind === "https" || spec.kind === "wrong-name" || spec.secure;
  const file = spec.kind === "wrong-name" ? "wrong" : "sink";
  const server = secure
    ? tls.createServer({ key: pem(`${file}.key`), cert: pem(`${file}.pem`), ALPNProtocols: ["http/1.1"] }, accept)
    : net.createServer(accept);
  server.on("tlsClientError", () => undefined);
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      resolve({
        port: (server.address() as net.AddressInfo).port,
        close: () => {
          closing = true;
          server.close();
          for (const socket of open) socket.destroy();
        },
      });
    });
  });
}

// Every listener a case will need is up before the fence, which refuses `listen`.
const listen = net.Server.prototype.listen;

// ── The fence, then the names ──────────────────────────────────────────────
const refused = (what: string) => new Error(`sb-replay: no network while recording (${what})`);
fence(refused, ({ host }: { host?: string }) => ["127.0.0.1", "sink.test", "other.test", "secure-proxy.test", "wrong.test", "refused.test", "localhost", "nope.invalid"].includes(String(host)));
net.Server.prototype.listen = listen;
(dns as any).lookup = (host: string, options: any, callback?: any) => {
  const done = callback ?? options;
  const all = typeof options === "object" && options.all;
  if (host.endsWith(".invalid")) {
    const error = Object.assign(new Error(`getaddrinfo ENOTFOUND ${host}`), { errno: -3008, code: "ENOTFOUND", syscall: "getaddrinfo", hostname: host });
    return process.nextTick(done, error);
  }
  return process.nextTick(done, null, all ? [{ address: "127.0.0.1", family: 4 }] : "127.0.0.1", 4);
};
syncBuiltinESMExports();

const require = createRequire(import.meta.url);
const http = require("node:http");
const https = require("node:https");
const undici = require("undici");
const browser = await import("../../../src/common/env-proxy.js");
const { fetchWithRetry } = await import("../../../src/common/fetch-with-retry.js");
const { pinnedDispatcher } = await import("../../../src/security/browser-security.js");
const { createLogger } = await import("../../../src/utils/logger.js");
createLogger("error", path.join(certs, "wire.log"));

// ── One case ───────────────────────────────────────────────────────────────
export type Step = { url: string; method?: string; headers?: Array<[string, string]>; body?: string; bytes?: boolean; redirect?: "manual"; timeout?: number };
export type Spec = { client: "global" | "pinned" | "agent" | "retry"; env?: Record<string, string>; servers: Record<string, Server>; steps: Step[] };

// A pinned fetch fails to its caller through `fetchWithPolicy`, whose port carries an error's
// name, message and code (where that is a string), and no cause.
const describeTop = (error: any): any => {
  const { name, message, code } = describe(error, 4);
  return { name, message, ...(typeof code === "string" ? { code } : {}) };
};
const describe = (error: any, depth = 0): any => {
  if (error === null || typeof error !== "object") return { value: String(error) };
  const out: any = { name: String(error.name), message: String(error.message) };
  for (const key of ["code", "errno", "syscall", "hostname"]) if (error[key] !== undefined) out[key] = error[key];
  if (error.cause !== undefined && depth < 4) out.cause = describe(error.cause, depth + 1);
  return out;
};

async function run(spec: Spec): Promise<unknown> {
  const seen: Array<[string, number, string]> = [];
  const running: Record<string, Running> = {};
  const ports = () => Object.fromEntries(Object.entries(running).map(([k, v]) => [k, v.port]));
  for (const [name, server] of Object.entries(spec.servers)) running[name] = await serve(name, server, seen, ports);
  const fill = (text: string) => text.replace(/\{(\w+)\}/gu, (all, name) => (running[name] ? String(running[name].port) : all));
  // Ports differ from run to run: they go back to their names.
  const mask = (value: any): any => {
    if (typeof value === "string") {
      let text = value;
      for (const [name, server] of Object.entries(running)) text = text.split(String(server.port)).join(`{${name}}`);
      // The port of this end, which Windows' connect names when it fails at once: any free one.
      return text.replace(/ - Local \((0\.0\.0\.0|::):\d+\)/g, " - Local ($1:$$LOCAL)");
    }
    if (Array.isArray(value)) return value.map(mask);
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, mask(v)]));
    return value;
  };
  for (const server of Object.values(spec.servers)) {
    for (const reply of server.replies ?? []) if (reply.send !== undefined) reply.send = reply.send.replace(/\{(\w+)\}/gu, (all, name) => (running[name] ? String(running[name].port) : all));
  }
  const before = Symbol.for("undici.globalDispatcher.1");
  const held = (globalThis as any)[before];
  let undo: (() => void) | undefined;
  const install = http.setGlobalProxyFromEnv;
  let agent: any;
  if (spec.env && spec.client === "global") {
    const env = Object.fromEntries(Object.entries(spec.env).map(([k, v]) => [k, fill(v)]));
    http.setGlobalProxyFromEnv = (value: any) => (undo = install(value));
    browser.installEnvProxy(env);
    http.setGlobalProxyFromEnv = install;
  }
  const results: unknown[] = [];
  const dispatchers: any[] = [];
  try {
    for (const step of spec.steps) {
      // A moment between two requests, in which undici takes the first one's connection back.
      if (results.length > 0) await new Promise((resolve) => setTimeout(resolve, 20));
      const url = fill(step.url);
      const headers = step.headers?.map(([k, v]) => [k, fill(v)] as [string, string]);
      const init: any = { signal: AbortSignal.timeout(step.timeout ?? 5000) };
      if (step.method !== undefined) init.method = step.method;
      // The pinned client is reached through `fetchWithPolicy`, whose headers are a record.
      if (headers) init.headers = spec.client === "pinned" ? Object.fromEntries(headers) : headers;
      if (step.body !== undefined) init.body = step.bytes ? Buffer.from(step.body, "latin1") : step.body;
      if (step.redirect) init.redirect = step.redirect;
      try {
        if (spec.client === "agent") {
          agent ??= browser.envProxyAgent(Object.fromEntries(Object.entries(spec.env!).map(([k, v]) => [k, fill(v)])));
          const target = new URL(url);
          results.push(await new Promise((resolve) => {
            const request = https.request({ host: target.hostname, port: target.port, path: "/", agent, headers: {} }, (response: any) => {
              response.resume();
              response.on("end", () => resolve({ status: response.statusCode }));
            });
            request.on("error", (error: any) => resolve({ error: { name: error.name, message: error.message } }));
            request.end();
          }));
          continue;
        }
        let response: any;
        if (spec.client === "pinned") {
          const dispatcher = pinnedDispatcher({ hostname: new URL(url).hostname, addresses: [{ address: "127.0.0.1", family: 4 }] } as any);
          dispatchers.push(dispatcher);
          response = await undici.fetch(url, { ...init, dispatcher });
        } else if (spec.client === "retry") {
          response = await fetchWithRetry(url, init, { maxRetries: 0, networkMaxRetries: 0, returnFinalResponse: true });
        } else response = await fetch(url, init);
        const out: any = {
          status: response.status,
          statusText: response.statusText,
          headers: [...response.headers],
          url: response.url,
          redirected: response.redirected,
        };
        try {
          out.body = response.body === null ? null : Buffer.from(await response.arrayBuffer()).toString("latin1");
        } catch (error) {
          out.bodyError = describe(error);
        }
        results.push(out);
      } catch (error) {
        // What was written before the refusal is still on its way to the server.
        const { code } = (error as any).cause ?? {};
        if (code === "UND_ERR_REQ_CONTENT_LENGTH_MISMATCH") await new Promise((resolve) => setTimeout(resolve, 50));
        results.push({ error: spec.client === "pinned" ? describeTop(error) : describe(error) });
      }
    }
  } finally {
    for (const dispatcher of dispatchers) await dispatcher.destroy();
    agent?.destroy();
    undo?.();
    (globalThis as any)[before] = held;
    for (const server of Object.values(running)) server.close();
  }
  return mask({ seen, results });
}

// ── The cases ──────────────────────────────────────────────────────────────
const record = recorder("sb-net/W2-NET wire");
let n = 0;
const add = async (label: string, spec: Spec): Promise<void> => {
  const input = structuredClone(spec);
  await record.caseAsync(`${label} ${++n}`, "wire", input, () => run(spec));
};
const answer = (status: string, headers: string[] = [], body = "ok"): Reply => ({
  send: `HTTP/1.1 ${status}\r\n${[...headers, `content-length: ${body.length}`].join("\r\n")}\r\n\r\n${body}`,
});
const raw = (send: string, close = true): Reply => ({ send, close });
const one = (replies: Reply[], steps: Step[], extra: Partial<Spec> = {}): Spec => ({ client: "global", servers: { A: { kind: "http", replies } }, steps, ...extra });
const get = (url = "http://127.0.0.1:{A}/"): Step => ({ url });

if (process.env.SB_EDGES) {
  const { edges } = await import("./wire-edges.js");
  await edges({ add, int, pick, chance, answer, raw, one, get });
  record.write(process.argv[2]);
  process.exit(0);
}

// Request bytes.
const HEADERS: Array<[string, string]> = [
  ["X-One", "1"], ["x-one", "2"], ["Accept", "application/json"], ["accept-language", "tr"], ["User-Agent", "invented/1"], ["Accept-Encoding", "identity"],
  ["Range", "bytes=0-5"], ["Authorization", "Bearer invented"], ["Content-Type", "application/json"], ["Content-Length", "999"], ["Host", "spoof.test"],
  ["Connection", "close"], ["Cookie", "a=1; b=2"], ["sec-fetch-mode", "navigate"], ["X-Empty", ""], ["X-Pad", "  padded  "], ["Origin", "http://o.test"],
  ["Referer", "http://r.test/x"], ["If-None-Match", "\"x\""], ["Cache-Control", "no-cache"], ["TE", "trailers"], ["Keep-Alive", "timeout=1"],
  ["Upgrade", "h2c"], ["Expect", "100-continue"], ["Transfer-Encoding", "chunked"], ["Pragma", "x"], ["DNT", "1"],
];
const PATHS = ["/", "", "/a/b", "/a%20b?q=1&r=%2F", "/a b", "/ü?ş=ğ", "/x/../y/./z", "//double//", "/p?", "/p#frag", "?only=query", "/%zz", "/a'b\"c<d>`{e}|f", "/\\back"];
const METHODS = ["GET", "get", "POST", "post", "PUT", "DELETE", "PATCH", "patch", "OPTIONS", "HEAD", "PROPFIND"];
const drawStep = (origin: string): Step => {
  const step: Step = { url: origin + pick(PATHS) };
  if (chance(0.7)) step.method = pick(METHODS);
  if (chance(0.7)) step.headers = Array.from({ length: 1 + int(5) }, () => pick(HEADERS));
  if (!/^(get|head)$/iu.test(step.method ?? "GET") && chance(0.6)) {
    step.body = pick(["", "{\"a\":1}", "héllo", "x".repeat(300)]);
    step.bytes = chance(0.3);
    if (step.bytes) step.body = Buffer.from(step.body).toString("latin1");
  }
  return step;
};
for (let i = 0; i < 90; i++) await add("bytes", one([answer("200 OK")], [drawStep(pick(["http://127.0.0.1:{A}", "http://sink.test:{A}", "http://localhost:{A}"]))]));
for (let i = 0; i < 30; i++) await add("pinned bytes", one([answer("200 OK")], [drawStep("http://sink.test:{A}")], { client: "pinned" }));
for (const client of ["global", "pinned"] as const) {
  for (let i = 0; i < 8; i++) {
    const step = i === 0 ? get("https://sink.test:{A}/s") : drawStep("https://sink.test:{A}");
    await add(`${client} tls`, { client, servers: { A: { kind: "https", replies: [answer("200 OK")] } }, steps: [step] });
  }
  await add(`${client} wrong name`, { client, servers: { A: { kind: "wrong-name", replies: [answer("200 OK")] } }, steps: [get("https://sink.test:{A}/")] });
  await add(`${client} userinfo`, one([answer("200 OK")], [get("http://u:p%40@sink.test:{A}/")], { client }));
}
// Answers.
const bytes = (b: Buffer) => b.toString("latin1");
const text = "compressed text ".repeat(20);
const coded: Array<[string, Buffer]> = [
  ["gzip", gzipSync(text)], ["x-gzip", gzipSync(text)], ["deflate", deflateSync(text)], ["deflate", deflateRawSync(text)], ["br", brotliCompressSync(text)],
  ["zstd", zstdCompressSync(text)], ["GZIP", gzipSync(text)], ["identity", Buffer.from(text)], ["compress", Buffer.from(text)],
  ["gzip", gzipSync(text).subarray(0, 20)], ["gzip", Buffer.from("not gzip at all")], ["deflate, gzip", gzipSync(deflateSync(text))],
  ["gzip", Buffer.concat([gzipSync("a"), gzipSync("b")])], ["gzip", Buffer.alloc(0)],
];
const answers: Array<[string, Reply]> = [
  ...coded.map(([coding, body]) => [`coded ${coding}`, answer("200 OK", [`content-encoding: ${coding}`], bytes(body))] as [string, Reply]),
  ["chunked", raw("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabc\r\n2;ext=1\r\nde\r\n0\r\nx-trailer: 1\r\n\r\n")],
  ["bad chunk size", raw("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\nabc\r\n0\r\n\r\n")],
  ["no chunk lf", raw("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabcXY0\r\n\r\n")],
  ["cut chunked", raw("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nab")],
  ["until close", raw("HTTP/1.1 200 OK\r\n\r\nall of it")],
  ["short body", raw("HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc")],
  ["no answer", raw("")],
  ["cut head", raw("HTTP/1.1 200 OK\r\ncontent-le")],
  ["not http", raw("SSH-2.0-x\r\n\r\n")],
  ["bad status", raw("HTTP/1.1 20x OK\r\n\r\n")],
  ["bad header", raw("HTTP/1.1 200 OK\r\nbad header\r\n\r\n")],
  ["bad length", raw("HTTP/1.1 200 OK\r\ncontent-length: 1x\r\n\r\na")],
  ["two lengths", raw("HTTP/1.1 200 OK\r\ncontent-length: 1\r\ncontent-length: 2\r\n\r\nab")],
  ["huge head", raw(`HTTP/1.1 200 OK\r\nx: ${"y".repeat(20000)}\r\n\r\n`)],
  ["continue", raw("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")],
  ["early hints", raw("HTTP/1.1 103 Early Hints\r\nlink: </a>\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")],
  ["switching", raw("HTTP/1.1 101 Switching Protocols\r\nupgrade: x\r\n\r\n")],
  ["no content", raw("HTTP/1.1 204 No Content\r\n\r\n")],
  ["not modified", raw("HTTP/1.1 304 Not Modified\r\ncontent-length: 5\r\n\r\n")],
  ["repeated headers", answer("201 Made Up Reason", ["Set-Cookie: a=1", "set-cookie: b=2", "X-Twice: 1", "x-twice:  2 ", "x-latin: caf\xe9"])],
  ["no reason", raw("HTTP/1.1 299\r\ncontent-length: 2\r\n\r\nok")],
  ["http 1.0", raw("HTTP/1.0 200 OK\r\n\r\nold")],
  ["bom", answer("200 OK", [], "\xef\xbb\xbfx")],
];
for (const [label, reply] of answers) {
  await add(label, one([reply], [get()]));
  await add(`pinned ${label}`, one([reply], [get("http://sink.test:{A}/")], { client: "pinned" }));
}
await add("head answer", one([raw("HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n")], [{ ...get(), method: "HEAD" }]));
// Reuse of a connection.
await add("kept", one([answer("200 OK"), answer("200 OK")], [get(), get()]));
await add("closed", one([answer("200 OK", ["connection: close"]), answer("200 OK")], [get(), get()]));
// Redirects.
for (const status of ["301", "302", "303", "307", "308"]) {
  for (const method of ["GET", "POST", "PUT"]) {
    const step: Step = { url: "http://127.0.0.1:{A}/from", method, headers: [["Authorization", "Bearer invented"], ["Content-Type", "a/b"], ["Cookie", "c=1"], ["X-Keep", "1"]] };
    if (method !== "GET") step.body = "payload";
    await add(`redirect ${status} same`, one([answer(`${status} R`, ["location: /to?x#y"]), answer("200 OK")], [step]));
    await add(`redirect ${status} cross`, { client: "global", steps: [structuredClone(step)], servers: { A: { kind: "http", replies: [answer(`${status} R`, ["location: http://sink.test:{B}/to"])] }, B: { kind: "http", replies: [answer("200 OK")] } } });
  }
}
for (const [label, location] of [["none", undefined], ["empty", ""], ["ftp", "ftp://x/"], ["bad", "http://["], ["bad port", "http://127.0.0.1:25/"], ["userinfo", "http://u:p@sink.test:{A}/n"], ["utf8", "/\xc3\xbc"], ["latin1", "/\xfc"]] as const) {
  await add(`location ${label}`, one([answer("302 Found", location === undefined ? [] : [`location: ${location}`]), answer("200 OK")], [get()]));
}
await add("manual redirect", one([answer("302 Found", ["location: /n"])], [{ ...get(), redirect: "manual" }]));
await add("too many", one(Array.from({ length: 25 }, () => answer("302 Found", ["location: /again"])), [get()]));
// Refusals before anything is sent.
const SILENT: Step[] = [
  { url: "nonsense" }, { url: "ftp://sink.test/" }, { url: "http://127.0.0.1:25/" }, { url: "http://nope.invalid/" }, { url: "https://nope.invalid/" },
  { url: "http://127.0.0.1:{A}/", method: "TRACE" }, { url: "http://127.0.0.1:{A}/", method: "CONNECT" }, { url: "http://127.0.0.1:{A}/", body: "x" },
  { url: "http://127.0.0.1:{A}/", method: "bad method" }, { url: "http://127.0.0.1:{A}/", headers: [["bad name", "1"]] },
  { url: "http://127.0.0.1:{A}/", headers: [["x", "a\nb"]] }, { url: "http://127.0.0.1:1/" },
];
for (const step of SILENT) {
  await add("refused", one([answer("200 OK")], [step]));
  await add("pinned refused", one([answer("200 OK")], [step], { client: "pinned" }));
}
// Proxies.
const sink = (kind: "http" | "https" = "http"): Server => ({ kind, replies: [answer("200 OK")] });
const NO_PROXY = ["", "sink.test", ".test", "*.test", "test", "other.test", "*", "sink.test:{A}", "sink.test:1", "SINK.TEST", "a.test, sink.test", "ink.test"];
for (const noProxy of NO_PROXY) {
  await add("no_proxy http", { client: "global", env: { http_proxy: "http://127.0.0.1:{P}", no_proxy: noProxy }, servers: { A: sink(), P: { kind: "connect", replies: [answer("200 OK", [], "via")] } }, steps: [get("http://sink.test:{A}/n")] });
  await add("no_proxy https", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}", NO_PROXY: noProxy }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/n")] });
  await add("no_proxy agent", { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:{P}", NO_PROXY: noProxy }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/")] });
}
for (const credentials of ["", "u:p@", "u@", "u%40x:p%20@", ":p@"]) {
  await add("forward", { client: "global", env: { HTTP_PROXY: `http://${credentials}127.0.0.1:{P}` }, servers: { P: { kind: "connect", replies: [answer("200 OK"), answer("200 OK")] } }, steps: [get("http://sink.test/f?x"), { url: "http://sink.test:8080/g", method: "POST", body: "b", headers: [["x", "1"]] }] });
  await add("tunnel", { client: "global", env: { HTTPS_PROXY: `http://${credentials}127.0.0.1:{P}` }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/t")] });
  await add("agent tunnel", { client: "agent", env: { HTTPS_PROXY: `http://${credentials}127.0.0.1:{P}` }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/")] });
  await add("socks", { client: "global", env: { HTTP_PROXY: `socks5://${credentials}127.0.0.1:{P}` }, servers: { A: sink(), P: { kind: "socks" } }, steps: [get("http://sink.test:{A}/s")] });
  await add("socks tls", { client: "global", env: { HTTPS_PROXY: `socks://${credentials}127.0.0.1:{P}` }, servers: { A: sink("https"), P: { kind: "socks" } }, steps: [get("https://sink.test:{A}/s")] });
}
for (const status of ["407 Proxy Authentication Required", "403 No", "502 Bad Gateway", "201 Created", "101 Switching"]) {
  const refuse: Server = { kind: "connect", replies: [answer(status, [], "")] };
  await add("tunnel refused", { client: "global", env: { HTTPS_PROXY: "http://u:p@127.0.0.1:{P}" }, servers: { P: refuse }, steps: [get("https://sink.test:4443/")] });
  await add("agent refused", { client: "agent", env: { HTTPS_PROXY: "http://u:p@127.0.0.1:{P}" }, servers: { P: structuredClone(refuse) }, steps: [get("https://sink.test:4443/")] });
  await add("forward status", { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [answer(status, [], "")] } }, steps: [get("http://sink.test/")] });
}
await add("secure proxy", { client: "global", env: { HTTPS_PROXY: "https://secure-proxy.test:{P}" }, servers: { A: sink("https"), P: { kind: "connect", secure: true } }, steps: [get("https://sink.test:{A}/p")] });
await add("secure proxy agent", { client: "agent", env: { HTTPS_PROXY: "https://secure-proxy.test:{P}" }, servers: { A: sink("https"), P: { kind: "connect", secure: true } }, steps: [get("https://sink.test:{A}/")] });
await add("secure proxy forward", { client: "global", env: { HTTP_PROXY: "https://secure-proxy.test:{P}" }, servers: { P: { kind: "connect", secure: true, replies: [answer("200 OK")] } }, steps: [get("http://sink.test/p")] });
await add("proxy refused", { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:1" }, servers: {}, steps: [get("http://sink.test/")] });
await add("proxy gone", { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:1" }, servers: {}, steps: [get("https://sink.test:4443/")] });
for (const [label, send] of [["method", "\x05\xff"], ["version", "\x04\x00"]] as const) {
  await add(`socks refuses ${label}`, { client: "global", env: { HTTP_PROXY: "socks5://127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{ send }] } }, steps: [get("http://sink.test:80/")] });
}
await add("socks refuses password", { client: "global", env: { HTTP_PROXY: "socks5://u:p@127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{}, { send: "\x01\x01" }] } }, steps: [get("http://sink.test:80/")] });
for (const code of [1, 2, 5, 8, 99]) {
  await add(`socks refuses connect ${code}`, { client: "global", env: { HTTP_PROXY: "socks5://127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{}, {}, { send: `\x05${String.fromCharCode(code)}\x00\x01\x00\x00\x00\x00\x00\x00` }] } }, steps: [get("http://sink.test:80/")] });
}

record.write(process.argv[2]);
process.exit(0);

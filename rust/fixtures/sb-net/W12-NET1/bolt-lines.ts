// The lines `@slack/bolt`, `@slack/web-api` and `@slack/socket-mode` print themselves, as the
// channel configures them: no logger is given, so their console logger at INFO writes. The real
// `App` runs against a Slack that this script plays on 127.0.0.1, one child process a case, for
// the loggers are numbered by process. `sb-channels/tests/w12_net1_bolt_lines.rs` plays the same.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/bolt-lines.ts rust/fixtures/sb-net/W12-NET1/bolt-lines.json
//
// With a third argument, a file of cases, it records those instead: `bolt-lines-more.json` is
// recorded from itself.
import { spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import net from "node:net";
import util from "node:util";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

/** What the Web API answers a method with; each entry once, the last one from then on. */
type Reply = { status?: number; body?: unknown; headers?: Record<string, string> };
/** What the socket's server does. */
type Socket =
  | "hello"
  | "garbage" // hello, then a frame no WebSocket has
  | "403"
  | "refused" // the address the URL names takes no connection
  | "no pong"
  | "no ping"
  | "silent" // the handshake is never answered
  | "hang up"; // hello, then the connection ends
type Case = {
  name: string;
  replies?: Record<string, Reply[]>;
  socket?: Socket;
  /** Envelopes sent after the hello. */
  envelopes?: unknown[];
  /** What the listeners of the app do. */
  listener?: "ack twice" | "ack late" | "throw";
  /** `app.client.chat.<method>(args)` calls made after `start`. */
  calls?: Array<[string, Record<string, unknown>]>;
  /** The names of files uploaded after `start`; their failures are not looked at. */
  uploads?: string[];
  /** Run in HTTP receiver mode; each request's method, path, body and what signs it. */
  requests?: Array<{ method?: string; path?: string; body?: string; type?: string; signature?: "good" | "bad" | "none" | "stale" | "no time" | "odd time" | "another version" }>;
  /** How long after the last step the case is watched, in milliseconds. */
  watch?: number;
  apps?: number;
  /** `app.stop()` before `start` has settled. */
  stop?: boolean;
};

const ok = { ok: true };
const auth: Reply = { body: { ok: true, user_id: "U0", bot_id: "B1", team_id: "T1" } };
const event = (id: string, payload: unknown, type = "events_api") => ({ envelope_id: id, type, payload, accepts_response_payload: false });
const message = (id: string) => event(id, { type: "event_callback", team_id: "T1", event: { type: "message", channel: "C1", user: "U1", text: "hi", ts: "1.0" } });
const command = (id: string) => event(id, { command: "/brain", text: "", user_id: "U1", channel_id: "C1", team_id: "T1" }, "slash_commands");

const cases: Case[] = process.argv[3] ? JSON.parse(readFileSync(process.argv[3], "utf8")) : [
  { name: "a token that is refused", replies: { "apps.connections.open": [{ body: { ok: false, error: "invalid_auth" } }] } },
  { name: "an error worth another try", replies: { "apps.connections.open": [{ body: { ok: false, error: "fatal_error" } }, { body: { ok: false, error: "invalid_auth" } }] }, watch: 6_000 },
  { name: "no address for a socket", replies: { "apps.connections.open": [{ body: ok }, { body: { ok: false, error: "invalid_auth" } }] }, watch: 6_000 },
  { name: "a server error", replies: { "apps.connections.open": [{ status: 500, body: "no" }, { body: { ok: false, error: "invalid_auth" } }] }, watch: 3_000 },
  { name: "a rate limit", replies: { "apps.connections.open": [{ status: 429, headers: { "retry-after": "1" }, body: "" }, { body: { ok: false, error: "invalid_auth" } }] }, watch: 3_000 },
  { name: "a rate limit without a time", replies: { "apps.connections.open": [{ status: 429, body: "" }, { body: { ok: false, error: "invalid_auth" } }] }, watch: 3_000 },
  { name: "warnings of an answer", replies: { "apps.connections.open": [{ body: { ok: false, error: "invalid_auth", response_metadata: { warnings: ["missing_charset", "superfluous_charset"], messages: ["[ERROR] bad thing ", "[WARN] odd thing", "plain"] } } }] } },
  { name: "a socket error", socket: "garbage", watch: 1_500 },
  { name: "a refused handshake", socket: "403", watch: 1_500 },
  { name: "a refused socket", socket: "refused", watch: 1_500 },
  { name: "the socket ends", socket: "hang up", watch: 1_500 },
  { name: "no pong", socket: "no pong", watch: 9_000 },
  { name: "no ping", socket: "no ping", watch: 32_000 },
  { name: "an unknown event", socket: "hello", envelopes: [event("e1", { type: "nonsense" }, "interactive")], watch: 800 },
  { name: "a failed authorization", socket: "hello", replies: { "auth.test": [{ body: { ok: false, error: "invalid_auth" } }] }, envelopes: [message("e1")], watch: 800 },
  { name: "a second ack", socket: "hello", listener: "ack twice", envelopes: [command("e1")], watch: 800 },
  { name: "an ack after the socket closed", socket: "hello", listener: "ack late", envelopes: [command("e1")], watch: 2_500 },
  { name: "a listener that throws", socket: "hello", listener: "throw", envelopes: [command("e1")], watch: 800 },
  { name: "an event that cannot be read", socket: "hello", envelopes: [event("e1", null), event("e2", { event: null }), event("e3", { event: { type: "message" } }, "interactive")], watch: 800 },
  {
    name: "a message without text",
    socket: "hello",
    calls: [
      ["postMessage", { channel: "C1", blocks: [] }],
      ["postMessage", { channel: "C1", text: "", blocks: [] }],
      ["postMessage", { channel: "C1", text: "  " }],
      ["postMessage", { channel: "C1", text: "x", thread_ts: "1.0" }],
      ["postMessage", { channel: "C1", text: "x", thread_ts: 2 }],
      ["postMessage", { channel: "C1", attachments: [{ color: "red" }] }],
      ["postMessage", { channel: "C1", attachments: [{ fallback: "f" }] }],
      ["postMessage", { channel: "C1", text: "x", attachments: [] }],
      ["postEphemeral", { channel: "C1", user: "U1", text: "" }],
      ["scheduleMessage", { channel: "C1", post_at: 1, text: "" }],
      ["update", { channel: "C1", ts: "1.0", text: "" }],
    ],
    watch: 500,
  },
  { name: "a second app", apps: 2, replies: { "apps.connections.open": [{ body: { ok: false, error: "invalid_auth" } }] } },
  {
    name: "requests to the receiver",
    requests: [
      { method: "GET", path: "/slack/events" },
      { path: "/other", body: "{}" },
      { body: "{}", signature: "none" },
      { body: "{}", signature: "bad" },
      { body: "{", signature: "good" },
      { body: "null", signature: "good" },
      { body: "payload=%7B", type: "application/x-www-form-urlencoded", signature: "good" },
      { body: JSON.stringify({ type: "nonsense" }), signature: "good" },
      { body: JSON.stringify({ command: "/brain", channel_id: "C1", team_id: "T1", user_id: "U1" }), signature: "good" },
    ],
    watch: 4_000,
  },
  {
    name: "requests that do not verify",
    requests: (["stale", "no time", "odd time", "another version"] as const).map((signature) => ({ body: "{}", signature })),
  },
  {
    name: "a request the app cannot read",
    requests: [
      { body: JSON.stringify({ type: "block_actions", actions: [{}] }), signature: "good" },
      { body: JSON.stringify({ event: { type: "message", user: null } }), signature: "good" },
    ],
    watch: 4_000,
  },
  { name: "stopped while connecting", socket: "silent", stop: true, watch: 500 },
  {
    name: "an envelope the app cannot read",
    socket: "hello",
    envelopes: [event("e1", { type: "block_actions", actions: [{}] }, "interactive"), event("e2", { event: { type: "message", user: null } })],
    watch: 800,
  },
  {
    name: "many warnings",
    replies: { "apps.connections.open": [{ body: { ok: false, error: "invalid_auth", response_metadata: { warnings: ["a_rather_long_warning_name_one", "a_rather_long_warning_name_two", "it's quoted"] } } }] },
  },
  { name: "a second ack over HTTP", listener: "ack twice", requests: [{ body: JSON.stringify({ command: "/brain", channel_id: "C1" }), signature: "good" }], watch: 500 },
  { name: "a listener that throws over HTTP", listener: "throw", requests: [{ body: JSON.stringify({ command: "/brain", channel_id: "C1" }), signature: "good" }], watch: 500 },
];

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

async function child(spec: Case): Promise<void> {
  fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1" || host === "localhost", { listen: true });
  const lines: Array<[string, string]> = [];
  for (const [method, stream] of [["debug", "out"], ["info", "out"], ["warn", "err"], ["error", "err"]] as const)
    console[method] = (...args: unknown[]) => void lines.push([stream, util.format(...args)]);
  const require = createRequire(import.meta.url);
  const bolt = createRequire(require.resolve("@slack/bolt"));
  const { App } = require("@slack/bolt");
  const { WebSocketServer } = bolt("ws");

  let socketUrl = "ws://127.0.0.1:1/socket";
  const sockets: any[] = [];
  if (spec.socket === "403") {
    const refusing = http.createServer((_q, s) => s.writeHead(403).end());
    await new Promise<void>((done) => refusing.listen(0, "127.0.0.1", done));
    socketUrl = `ws://127.0.0.1:${(refusing.address() as net.AddressInfo).port}/socket`;
  } else if (spec.socket === "silent") {
    const silent = net.createServer(() => {});
    await new Promise<void>((done) => silent.listen(0, "127.0.0.1", done));
    socketUrl = `ws://127.0.0.1:${(silent.address() as net.AddressInfo).port}/socket`;
  } else if (spec.socket !== undefined && spec.socket !== "refused") {
    const server = new WebSocketServer({ port: 0, host: "127.0.0.1", autoPong: spec.socket !== "no pong" });
    await new Promise<void>((done) => server.on("listening", done));
    socketUrl = `ws://127.0.0.1:${server.address().port}/socket`;
    let first = true;
    server.on("connection", (ws: any) => {
      sockets.push(ws);
      ws.on("error", () => {});
      ws.send(JSON.stringify({ type: "hello" }));
      if (!first) return;
      first = false;
      if (spec.socket === "hello" || spec.socket === "garbage" || spec.socket === "hang up") {
        const ping = setInterval(() => ws.readyState === 1 && ws.ping(), 1_000);
        ws.on("close", () => clearInterval(ping));
      } else if (spec.socket === "no pong") {
        const ping = setInterval(() => ws.readyState === 1 && ws.ping(), 1_000);
        ws.on("close", () => clearInterval(ping));
      } else ws.ping();
      setTimeout(() => {
        for (const envelope of spec.envelopes ?? []) ws.send(JSON.stringify(envelope));
        // Reserved bits set: no frame of the protocol.
        if (spec.socket === "garbage") ws._socket.write(Buffer.from([0xf1, 0x00]));
        if (spec.socket === "hang up") ws._socket.destroy();
      }, 300);
    });
  }

  const counts: Record<string, number> = {};
  const api = http.createServer((request, response) => {
    let body = "";
    request.on("data", (part) => (body += part));
    request.on("end", () => {
      const method = request.url!.split("/").pop()!;
      const list = spec.replies?.[method] ?? (method === "auth.test" ? [auth] : method === "apps.connections.open" ? [{ body: { ok: true, url: socketUrl } }] : [{ body: ok }]);
      const reply = list[Math.min(counts[method] ?? 0, list.length - 1)]!;
      counts[method] = (counts[method] ?? 0) + 1;
      // `ok` without a URL, and with the socket's.
      const text = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
      response.writeHead(reply.status ?? 200, { "content-type": "application/json", ...reply.headers }).end(text);
    });
  });
  await new Promise<void>((done) => api.listen(0, "127.0.0.1", done));
  const apiUrl = `http://127.0.0.1:${(api.address() as net.AddressInfo).port}/api/`;

  const httpMode = spec.requests !== undefined;
  const make = () =>
    new App({
      token: "invented-bot",
      signingSecret: "invented",
      appToken: "invented-app",
      socketMode: !httpMode,
      // The retries stay the libraries' own, as the channel leaves them.
      clientOptions: { slackApiUrl: apiUrl },
    });
  let port = 0;
  if (httpMode) {
    const probe = net.createServer();
    await new Promise<void>((done) => probe.listen(0, "127.0.0.1", done));
    port = (probe.address() as net.AddressInfo).port;
    await new Promise<void>((done) => void probe.close(() => done()));
  }
  let app: any;
  for (let i = 0; i < (spec.apps ?? 1); i++) app = make();
  app.error(async () => {});
  app.command("/brain", async ({ ack }: any) => {
    if (spec.listener === "throw") throw new Error("the listener's own");
    if (spec.listener === "ack late") {
      for (const ws of sockets) ws.close();
      await sleep(1_000);
    }
    await ack();
    if (spec.listener === "ack twice") await ack();
  });
  app.message(async () => {});
  process.on("unhandledRejection", (e: any) => lines.push(["unhandled", String(e?.message ?? e)]));
  const started = httpMode ? app.start({ port, host: "127.0.0.1" }) : app.start();
  if (spec.stop) {
    await sleep(500);
    void app.stop();
  }
  await Promise.race([started.catch((e: Error) => lines.push(["start", String(e?.message ?? e)])), sleep(4_000)]);
  for (const [method, args] of spec.calls ?? []) await app.client.chat[method](args);
  for (const filename of spec.uploads ?? []) await app.client.files.uploadV2({ channel_id: "C1", file: Buffer.from("x"), filename }).catch(() => {});
  for (const request of spec.requests ?? []) {
    const body = request.body ?? "";
    const signature = request.signature;
    const ts = signature === "stale" ? "1000" : signature === "odd time" ? "soon" : String(Math.floor(Date.now() / 1000));
    const hash = createHmac("sha256", "invented").update(`v0:${ts}:${body}`).digest("hex");
    const headers: Record<string, string> = { "content-type": request.type ?? "application/json" };
    if (request.signature !== "none") {
      headers["x-slack-signature"] = `${signature === "another version" ? "v1" : "v0"}=${signature === "bad" ? "0".repeat(64) : hash}`;
      if (signature !== "no time") headers["x-slack-request-timestamp"] = ts;
    }
    const status = await new Promise((done) => {
      const sent = http.request({ host: "127.0.0.1", port, method: request.method ?? "POST", path: request.path ?? "/slack/events", headers }, (r) => {
        r.resume();
        r.on("end", () => done(r.statusCode));
      });
      sent.on("error", (e) => done(e.message));
      setTimeout(() => done("none"), 4_000);
      sent.end(body);
    });
    lines.push(["status", String(status)]);
  }
  await sleep(spec.watch ?? 300);
  const masked = lines.map(([stream, line]) => [stream, line.replace(/127\.0\.0\.1:\d+/gu, "127.0.0.1:{port}").replace(/127\.0\.0\.1:\{port\}\/api/gu, "{api}")]);
  process.stdout.write(`\u0001${JSON.stringify(masked)}\u0001`);
  process.exit(0);
}

async function main(): Promise<void> {
  if (process.env.SB_CASE) return child(cases[Number(process.env.SB_CASE)]!);
  const out: unknown[] = [];
  for (const [index, spec] of cases.entries()) {
    const text = await new Promise<string>((done, fail) => {
      const run = spawn(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { env: { ...process.env, SB_CASE: String(index) }, stdio: ["ignore", "pipe", "inherit"] });
      let said = "";
      run.stdout.on("data", (part) => (said += part));
      run.on("exit", (code) => (code === 0 ? done(said) : fail(new Error(`${spec.name}: ${code}`))));
    });
    out.push({ ...spec, lines: JSON.parse(text.split("\u0001")[1]!) });
  }
  writeFileSync(process.argv[2]!, `${JSON.stringify(out, null, 1).replace(/\(node:\d+\)/g, "(node:<pid>)")}\n`);
}
void main();

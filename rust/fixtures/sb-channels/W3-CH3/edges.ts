// Records Bolt's HTTP receiver and the Socket Mode client by themselves, against clients and
// servers on loopback that this script plays. `record.mjs` cannot run this (its sandbox refuses
// to listen), so it runs by itself and lets connections to loopback through only:
//
//   SB_REPLAY_OUT=rust/fixtures/sb-channels/W3-CH3/edges.json \
//     node --import tsx rust/fixtures/sb-channels/W3-CH3/edges.ts
//
// The cases whose expected words are the system's own (a reset connection) go to a file of
// their own, `edges-system.json`, recorded by the same command with `SB_SYSTEM=1` added.
import { createHmac } from "node:crypto";
import { createRequire } from "node:module";
import net from "node:net";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { cases } from "./edges-cases.js";

const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const to = typeof first === "object" ? first : { port: first, host: args[1] };
  if (to.host !== "127.0.0.1") throw new Error(`no network: ${to.host}`);
  return (connect as any).apply(this, args);
} as never;
for (const key of Object.keys(process.env)) if (/proxy|^SLACK_/i.test(key)) delete process.env[key];
for (const key of ["debug", "info", "warn", "error"] as const) console[key] = () => {};

const require = createRequire(import.meta.url);
const bolt = createRequire(require.resolve("@slack/bolt"));
const HTTPReceiver = bolt("@slack/bolt/dist/receivers/HTTPReceiver.js").default;
const { SocketModeClient } = bolt("@slack/socket-mode");
const { WebSocketServer } = bolt("ws");
const { WebClient } = bolt("@slack/web-api");
const axios = createRequire(bolt.resolve("@slack/web-api"))("axios");

const json = JSON.stringify;
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
const unhandled: string[] = [];
process.on("unhandledRejection", (e: any) => void unhandled.push(String(e?.message ?? e)));

type Log = (line: string) => void;
const settled = (log: Log, name: string, promise: Promise<unknown>) =>
  promise.then(
    () => log(`${name} ok`),
    (e: any) => log(`${name} err ${e?.message ?? e} ${e?.code ?? "-"}`),
  );

async function freePort(): Promise<number> {
  const probe = net.createServer();
  await new Promise<void>((done) => probe.listen(0, "127.0.0.1", done));
  const { port } = probe.address() as net.AddressInfo;
  await new Promise<void>((done) => void probe.close(() => done()));
  return port;
}

/** Sends the bytes of one request and shows what comes back. */
function exchange(port: number, input: any, log: Log): Promise<void> {
  const ts = input.timestamp ?? String(Math.floor(Date.now() / 1000));
  const hash = createHmac("sha256", "invented").update(`v0:${ts}:${input.body}`).digest("hex");
  const lines: string[] = input.headers ?? ["content-type: application/json", "x-slack-signature: v0=HASH", "x-slack-request-timestamp: TS"];
  const head = [
    `${input.method ?? "POST"} ${input.path ?? "/slack/events"} HTTP/1.1`,
    "host: 127.0.0.1",
    "connection: close",
    `content-length: ${Buffer.byteLength(input.body)}`,
    ...lines.map((l) => l.replace("HASH", hash).replace("TS", ts)),
  ];
  return new Promise((done) => {
    const socket = net.connect({ port, host: "127.0.0.1" });
    let raw = "";
    const end = () => {
      clearTimeout(timer);
      socket.destroy();
      const [top = "", framed = ""] = raw.split("\r\n\r\n");
      // Node sends chunks; their framing is not the receiver's.
      const body = /^transfer-encoding: chunked$/im.test(top) ? framed.replace(/^[0-9a-f]+\r\n|\r\n0$/g, "").replace(/^0$/, "") : framed;
      const type = /^content-type: (.*)$/im.exec(top)?.[1] ?? "-";
      log(raw === "" ? "no answer" : `response ${top.split(" ")[1]} ${type} ${body}`);
      done();
    };
    const timer = setTimeout(end, 6500);
    socket.setEncoding("utf8").on("data", (c) => (raw += c)).on("end", end).on("error", () => {});
    socket.write(`${head.join("\r\n")}\r\n\r\n${input.body}`);
  });
}

/** What the app does with an event: acknowledges it as the case says. */
function app(input: any, log: Log) {
  return async ({ body, ack }: any) => {
    log(`event ${json(body)}`);
    const plan = input.plan ?? {};
    if (plan.after) await sleep(plan.after);
    if (plan.throwsFirst) throw new Error("the app failed");
    for (let i = 0; i < (plan.acks ?? 1); i++) await settled(log, "ack", ack(plan.response));
    if (plan.throws) throw new Error("the app failed");
  };
}

async function receive(input: any, log: Log): Promise<void> {
  const port = await freePort();
  const receiver = new HTTPReceiver({ signingSecret: "invented" });
  receiver.init({ processEvent: app(input, log) });
  await receiver.start({ port, host: "127.0.0.1" });
  for (const request of input.requests) await exchange(port, request, log);
  await receiver.stop();
}

async function serving(input: any, log: Log): Promise<void> {
  const port = await freePort();
  const receiver = new HTTPReceiver({ signingSecret: "invented" });
  receiver.init({ processEvent: app(input, log) });
  const taken = net.createServer();
  const open: net.Socket[] = [];
  // An answer and the end of the server it waited for come together.
  const late: string[] = [];
  for (const step of input.steps) {
    if (step === "take") await new Promise<void>((done) => taken.listen(port, "127.0.0.1", done));
    else if (step === "free") await new Promise<void>((done) => void taken.close(() => done()));
    else if (step === "idle") {
      const socket = net.connect({ port, host: "127.0.0.1" });
      await new Promise<void>((done) => socket.on("connect", () => done()));
      socket.on("error", () => {});
      open.push(socket);
      await sleep(100);
    } else if (step === "request") {
      void exchange(port, { body: '{"type":"x"}' }, (line) => void late.push(line));
      await sleep(100);
    } else {
      const done = step === "start" ? receiver.start({ port, host: "127.0.0.1" }) : receiver.stop();
      let pending = true;
      const shown = settled((l) => log(l.replaceAll(String(port), "PORT")), step, done).then(() => (pending = false));
      await Promise.race([shown, sleep(1500)]);
      if (pending) log(`${step} pending`);
    }
  }
  for (const socket of open) socket.destroy();
  await sleep(200);
  late.forEach(log);
  await receiver.stop().catch(() => {});
}

// ---- Socket Mode --------------------------------------------------------------

const answers = new Map<string, () => string>();
const overHttp = axios.getAdapter(["http"]);
axios.defaults.adapter = async (config: any) => {
  const answer = answers.get(new URL(config.url).hostname);
  if (!answer) return overHttp(config);
  return { status: 200, headers: { "content-type": "application/json" }, data: answer(), config, request: { path: "" } };
};

async function socket(input: any, all: Log, name: string): Promise<void> {
  let over = false;
  const log: Log = (line) => {
    if (!over) all(line);
  };
  const began = Date.now();
  const at = () => `${Math.floor((Date.now() - began) / 1000)}s`;
  let latest: any;
  let connections = 0;
  const server = new WebSocketServer({ port: 0, host: "127.0.0.1", autoPong: !input.silent });
  await new Promise((done) => server.on("listening", done));
  server.on("connection", (ws: any) => {
    latest = ws;
    const plan = input.connections?.[connections++] ?? {};
    log(`connected ${at()}`);
    ws.on("message", (m: Buffer) => log(`frame ${m}`));
    ws.on("ping", () => input.silent && log("ping"));
    ws.on("close", (code: number) => log(`closed ${code} ${at()}`));
    if (plan.drop) ws.terminate();
    else if (!plan.quiet) ws.send('{"type":"hello"}');
  });
  const host = `case-${name.replace(/[^a-z]+/gi, "-").toLowerCase()}`;
  const planned = structuredClone(input.answers ?? []);
  answers.set(host, () => {
    log(`open ${at()}`);
    return planned.shift() ?? json({ ok: true, url: `ws://127.0.0.1:${server.address().port}/` });
  });
  const client = new SocketModeClient({ appToken: "xa" + "pp-invented", clientOptions: { slackApiUrl: `http://${host}/api/` } });
  const acks: ((response?: unknown) => Promise<void>)[] = [];
  client.on("slack_event", ({ ack, body }: any) => {
    const shown = json(body) ?? "undefined";
    log(`envelope ${shown.length > 200 ? shown.length : shown}`);
    acks.push(ack);
  });
  for (const step of input.steps) {
    if (step.start) void settled(log, "start", client.start());
    else if (step.stop) void client.disconnect();
    else if (step.big) latest.send(json({ type: "slash_commands", payload: "x".repeat(step.big) }));
    else if (step.send !== undefined) latest.send(step.send);
    else if (step.drop) latest.terminate();
    // The server reads nothing for a while.
    else if (step.hold) latest.pause();
    else if (step.release) latest.resume();
    else if (step.ack !== undefined) void settled(log, "ack", acks[step.ack]!(step.response));
    await sleep(step.wait ?? 150);
  }
  over = true;
  client.shuttingDown = true;
  for (const ws of server.clients) ws.terminate();
  server.close();
}

// ---- the Web API client -------------------------------------------------------

/** One call to a server that answers with the bytes given and ends as the case says. */
async function network(input: any, log: Log): Promise<void> {
  const server = net.createServer((peer) => {
    peer.on("error", () => {});
    peer.once("data", () => {
      if (input.answer) peer.write(input.answer);
      setTimeout(() => (input.end === "reset" ? peer.resetAndDestroy() : peer.end()), 50);
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address() as net.AddressInfo;
  if (input.end === "refuse") await new Promise<void>((done) => void server.close(() => done()));
  const web = new WebClient("xo" + "xb-invented", { slackApiUrl: `http://127.0.0.1:${port}/api/`, retryConfig: { retries: 0 } });
  await settled((line) => log(line.replaceAll(String(port), "PORT")), "call", web.apiCall("auth.test"));
  server.close();
}

const record = recorder("sb-channels/W3-CH3");
const runners: Record<string, (input: any, log: Log, name: string) => Promise<void>> = { receive, serving, socket, network };
const system = process.env["SB_SYSTEM"] === "1";
const done = await Promise.all(
  cases.filter(([, , input]) => (input?.end === "reset") === system).map(async ([name, op, input]) => {
    const lines: string[] = [];
    await runners[op]!(input, (line) => void lines.push(line), name);
    return [name, op, input, lines] as const;
  }),
);
for (const [name, op, input, lines] of done) record.case(name, op, input, () => lines);
if (!system) record.case("rejections nobody handles", "unhandled", null, () => unhandled.sort());
record.write();
process.exit(0);

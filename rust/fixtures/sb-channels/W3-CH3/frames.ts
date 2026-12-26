// Records what the original puts on the wire: the channel with the real Bolt, against a fake
// Slack on loopback. `record.mjs` cannot run this (its sandbox refuses to listen), so it runs by
// itself and lets connections to loopback through only:
//
//   SB_REPLAY_OUT=rust/fixtures/sb-channels/W3-CH3/frames.json \
//     node --import tsx rust/fixtures/sb-channels/W3-CH3/frames.ts
import crypto, { createHmac } from "node:crypto";
import http from "node:http";
import { createRequire, registerHooks, syncBuiltinESMExports } from "node:module";
import net from "node:net";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (this: net.Socket, ...args: any[]) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const to = typeof first === "object" ? first : { port: first, host: args[1] };
  if (to.host !== "127.0.0.1" && to.host !== "localhost") throw new Error(`no network: ${to.host}`);
  return (connect as any).apply(this, args);
} as never;
for (const key of Object.keys(process.env)) if (/proxy|^SLACK_|^BIND_HOST/i.test(key)) delete process.env[key];

const data = (source: string) => "data:text/javascript," + encodeURIComponent(source);
const logger = data(`
  const at = (level) => (message, meta) => globalThis.__log(level, message, meta);
  const one = { info: at("info"), warn: at("warn"), error: at("error"), debug: at("debug") };
  export const getLogger = () => one;
  export const getLoggerSafe = () => one;
`);
registerHooks({
  resolve(specifier, context, next) {
    const found = next(specifier, context);
    if (found.url.endsWith("/src/utils/logger.ts")) return { url: logger, shortCircuit: true };
    return found;
  },
});

let ids = 0;
crypto.randomUUID = (() => {
  if (new Error().stack!.includes("message-queue")) return `queue-${Math.random()}`;
  return `${String(++ids).padStart(8, "0")}-0000-4000-8000-000000000000`;
}) as never;
syncBuiltinESMExports();

const require = createRequire(import.meta.url);
const bolt = require.resolve("@slack/bolt");
const { WebClient } = createRequire(bolt)("@slack/web-api");
const { WebSocketServer } = createRequire(bolt)("ws");

const src = "../../../../src";
const { SlackChannel } = await import(`${src}/channels/slack/app.js`);

// ---- the fake Slack -----------------------------------------------------------

let wire: string[] = [];
let frames: string[] = [];
let client: string[] = [];
(globalThis as any).__log = (level: string, message: string, meta?: unknown) => {
  if (level !== "debug") client.push(`log ${level} ${message}${meta === undefined ? "" : " " + JSON.stringify(meta)}`);
};

let origin = "";
let socket: any;
let connections = 0;
const plans = new Map<string, { status: number; headers?: Record<string, string>; body: string }[]>();
let posted = 0;

function answer(path: string): { status: number; headers?: Record<string, string>; body: string } {
  const method = path.replace(/^\/api\//, "");
  const planned = plans.get(method)?.shift();
  if (planned) return planned;
  const ok = (more: Record<string, unknown> = {}) => ({ status: 200, body: JSON.stringify({ ok: true, ...more }) });
  if (method === "auth.test") return ok({ user_id: "UBOT", bot_id: "BBOT" });
  if (method === "apps.connections.open") return ok({ url: `${origin.replace("http", "ws")}/link` });
  if (method === "chat.postMessage") return ok({ ts: `1700000000.00000${++posted}` });
  if (method === "files.getUploadURLExternal") return ok({ upload_url: `${origin}/upload/1`, file_id: "F1" });
  if (method === "files.completeUploadExternal") return ok({ files: [{ id: "F1" }] });
  return ok();
}

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    let body = Buffer.concat(chunks).toString("latin1");
    const type = String(req.headers["content-type"] ?? "");
    const boundary = /boundary=(.*)$/.exec(type)?.[1];
    if (boundary) body = body.replaceAll(boundary, "BOUNDARY");
    wire.push(
      JSON.stringify([req.method, req.url, req.headers["authorization"] ?? null, type.replace(/boundary=.*/, "boundary=BOUNDARY"), body.replaceAll(origin, "<origin>")]),
    );
    const reply = req.url!.startsWith("/upload") || req.url!.startsWith("/respond") ? { status: 200, body: "ok" } : answer(req.url!);
    res.writeHead(reply.status, { "content-type": "application/json", ...reply.headers });
    res.end(reply.body);
  });
});
const sockets = new WebSocketServer({ server, path: "/link" });
sockets.on("connection", (ws: any) => {
  socket = ws;
  connections++;
  ws.on("message", (m: Buffer) => frames.push(m.toString()));
  ws.on("close", (code: number) => frames.push(`close ${code}`));
  ws.send(JSON.stringify({ type: "hello", num_connections: 1 }));
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
origin = `http://127.0.0.1:${(server.address() as net.AddressInfo).port}`;
const derive = WebClient.prototype.deriveRequestUrl;
WebClient.prototype.deriveRequestUrl = function (url: string) {
  return derive.call(this, url.startsWith("http") ? url : `${origin}/api/${url}`);
};

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
async function until(what: () => boolean): Promise<void> {
  for (let i = 0; i < 1500 && !what(); i++) await sleep(10);
  if (!what()) throw new Error(`never happened: ${what}\n${wire.join("\n")}\n${frames.join("\n")}`);
  await sleep(80);
}

const record = recorder("sb-channels/W3-CH3");
/** One step: what it did on the wire, on the socket and in the process. */
function step(name: string): void {
  // Bolt's own auth.test is still in flight when the channel connects, on a connection of its
  // own: which request the server reads first is chance. The replay scenarios hold the order of
  // the calls; here the two connect steps hold which requests are made.
  if (name.endsWith(" connect")) wire.sort();
  record.case(name, "frames", null, () => ({ wire, frames, client }));
  wire = [];
  frames = [];
  client = [];
}
const watch = (name: string, promise: Promise<unknown>) =>
  promise.then(
    () => void client.push(`${name} ok`),
    (error) => void client.push(`${name} err ${error.message}`),
  );

// ---- socket mode --------------------------------------------------------------

const slack: any = new SlackChannel({ botToken: "xo" + "xb-invented", signingSecret: "invented", appToken: "xa" + "pp-invented", allowedWorkspaces: ["T1"], allowedUserIds: ["U1"] });
slack.onMessage(async (m: any) => void client.push(`handler ${m.chatId} ${m.userId} ${m.text}`));
slack.setFeedbackHandler({
  recordResponse: () => {},
  react: (type: string, target: any) => void client.push(`react ${type} ${target.chatId} ${target.messageRef}`),
});

const envelope = (type: string, id: string, payload: unknown) => socket.send(JSON.stringify({ type, envelope_id: id, payload, accepts_response_payload: type !== "events_api" }));
const event = (id: string, inner: Record<string, unknown>) => envelope("events_api", id, { type: "event_callback", team_id: "T1", event: inner });
const message = (id: string, user: string, text: string, more: Record<string, unknown> = {}) =>
  event(id, { type: "message", user, team: "T1", channel: "C123", text, ts: "1700000100.000200", ...more });
const slash = (id: string, text: string) =>
  envelope("slash_commands", id, { command: "/strada-ask", user_id: "U1", team_id: "T1", channel_id: "C123", trigger_id: "tr", text, response_url: `${origin}/respond/${id}` });

await watch("connect", slack.connect());
await until(() => wire.length >= 3);
step("socket connect");

await watch("sendText", slack.sendText("C123:1700000000.000100", "hi & <x> ~ * ' () é 😀"));
step("socket send text");

void watch("confirm", slack.requestConfirmation({ chatId: "C123", question: "Go?" }));
await until(() => wire.length >= 1);
envelope("interactive", "e-click", { type: "block_actions", actions: [{ action_id: "confirm_000000020000_opt0" }], channel: { id: "C123" }, user: { id: "U1", team_id: "T1" }, team: { id: "T1" }, message: { ts: "1.1" }, response_url: `${origin}/respond/click` });
await until(() => wire.length >= 2 && frames.length >= 1 && client.length >= 1);
step("socket confirmation");

message("e-msg", "U1", "<@UBOT> hello");
await until(() => frames.length >= 1 && client.some((l) => l.startsWith("handler")));
step("socket message");

message("e-refused", "U9", "x");
await until(() => frames.length >= 1 && wire.length >= 1);
step("socket refused message");

message("e-own", "UBOT", "mine");
message("e-bot", "U1", "bot", { subtype: "bot_message", bot_id: "BBOT" });
message("e-changed", "U1", "edited", { subtype: "message_changed" });
await until(() => frames.length >= 3);
step("socket ignored messages");

slash("e-ask", "what & why");
await until(() => frames.length >= 1 && wire.length >= 1);
step("socket command");

slash("e-empty", "");
await until(() => frames.length >= 1);
step("socket command answered in the ack");

event("e-react", { type: "reaction_added", user: "U1", reaction: "+1", item: { type: "message", channel: "C123", ts: "1.2" } });
await until(() => frames.length >= 1 && client.length >= 1);
step("socket reaction");

envelope("interactive", "e-view", { type: "view_submission", view: {}, user: { id: "U1" }, team: { id: "T1" } });
socket.send("not json");
await sleep(300);
step("socket unhandled");

await watch("upload", slack.uploadFile("C123", Buffer.from("plain words"), "a b.txt", { initialComment: "see", title: "T", threadTs: "1700000000.000100" }));
step("upload");

await watch("upload", slack.uploadFile("C123", Buffer.from("x"), "é.txt"));
step("upload bare");

plans.set("chat.postMessage", [{ status: 429, headers: { "retry-after": "1" }, body: "{}" }]);
await watch("sendText", slack.sendText("C123", "again"));
step("rate limited");

plans.set("views.open", [{ status: 200, body: JSON.stringify({ ok: false, error: "expired_trigger_id" }) }]);
await watch("modal", slack.openModal("tr", { type: "modal", blocks: [], title: { type: "plain_text", text: "a b" } }));
step("platform error");

socket.send(JSON.stringify({ type: "disconnect", reason: "refresh_requested" }));
await until(() => connections >= 2 && wire.length >= 1);
step("socket reconnect");

await watch("disconnect", slack.disconnect());
await until(() => frames.length >= 1);
step("socket disconnect");

// ---- HTTP mode ----------------------------------------------------------------

const probe = net.createServer();
await new Promise<void>((done) => probe.listen(0, "127.0.0.1", done));
const port = (probe.address() as net.AddressInfo).port;
await new Promise<void>((done) => void probe.close(() => done()));

const web: any = new SlackChannel({ botToken: "xo" + "xb-invented", signingSecret: "invented", socketMode: false, port, allowedWorkspaces: ["T1"], allowedUserIds: ["U1"] });
web.onMessage(async (m: any) => void client.push(`handler ${m.chatId} ${m.userId} ${m.text}`));
await watch("connect", web.connect());
await until(() => wire.length >= 2);
step("http connect");

function post(path: string, body: string, options: { type?: string; signed?: boolean | string; age?: number; method?: string } = {}): Promise<void> {
  const ts = String(Math.floor(Date.now() / 1000) - (options.age ?? 0));
  const signature = typeof options.signed === "string" ? options.signed : "v0=" + createHmac("sha256", "invented").update(`v0:${ts}:${body}`).digest("hex");
  const headers: Record<string, string> = { "content-type": options.type ?? "application/json" };
  if (options.signed !== false) Object.assign(headers, { "x-slack-signature": signature, "x-slack-request-timestamp": ts });
  return new Promise((done, fail) => {
    const req = http.request({ host: "127.0.0.1", port, path, method: options.method ?? "POST", headers }, (res) => {
      const chunks: Buffer[] = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => {
        client.push(`response ${res.statusCode} ${res.headers["content-type"] ?? "-"} ${Buffer.concat(chunks).toString()}`);
        done();
      });
    });
    req.on("error", fail);
    req.end(body);
  });
}
const form = "application/x-www-form-urlencoded";
const json = JSON.stringify;
const verification = json({ type: "url_verification", challenge: "abc & <d>" });
await post("/slack/events", verification);
await post("/slack/events?x=1", verification);
await post("/slack/events/", verification);
await post("/other", verification);
await post("/slack/events", verification, { method: "PUT" });
await post("/slack/events", verification, { signed: false });
await post("/slack/events", verification, { signed: "v0=00" });
await post("/slack/events", verification, { age: 299 });
await post("/slack/events", verification, { age: 302 });
await post("/slack/events", verification, { age: -600 });
await post("/slack/events", "{not json");
await post("/slack/events", "ssl_check=1&token=t", { type: form, signed: false });
await post("/slack/events", json({ ssl_check: 1 }));
step("http verification");

await post("/slack/events", new URLSearchParams({ command: "/strada-ask", user_id: "U1", team_id: "T1", channel_id: "C123", text: "", response_url: `${origin}/respond/h1` }).toString(), { type: form });
await post("/slack/events", new URLSearchParams({ command: "/strada-ask", user_id: "U1", team_id: "T1", channel_id: "C123", text: "q +é", response_url: `${origin}/respond/h2` }).toString(), { type: form });
await until(() => wire.length >= 1);
step("http commands");

await post("/slack/events", json({ type: "event_callback", team_id: "T1", event: { type: "message", user: "U1", team: "T1", channel: "C123", text: "over http", ts: "1700000100.000200" } }));
await until(() => client.some((l) => l.startsWith("handler")));
step("http event");

void web.requestConfirmation({ chatId: "C123", question: "Go?" }).then((v: string) => client.push(`confirm ok ${v}`));
await until(() => wire.length >= 1);
await post("/slack/events", new URLSearchParams({ payload: json({ type: "block_actions", actions: [{ action_id: `confirm_0000000${ids}0000_opt1` }], channel: { id: "C123" }, user: { id: "U1", team_id: "T1" }, message: { ts: "1.1" } }) }).toString(), { type: form });
await until(() => wire.length >= 2 && client.length >= 2);
step("http confirmation");

await post("/slack/events", new URLSearchParams({ payload: json({ type: "view_submission", view: {}, user: { id: "U1" }, team: { id: "T1" } }) }).toString(), { type: form });
step("http unhandled");

await watch("disconnect", web.disconnect());
await post("/slack/events", verification).catch((e) => void client.push(`refused ${e.code}`));
step("http disconnect");

record.write();
process.exit(0);

// The inputs of edges.ts.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export type Case = [name: string, op: "receive" | "serving" | "socket" | "network", input: any];
export const cases: Case[] = [];
const json = JSON.stringify;

// ---- the HTTP receiver --------------------------------------------------------

const signed = ["x-slack-signature: v0=HASH", "x-slack-request-timestamp: TS"];
const FORM = "content-type: application/x-www-form-urlencoded";
const receive = (name: string, requests: any[], plan?: any) => cases.push([`http ${name}`, "receive", { requests, ...(plan && { plan }) }]);
const body = '{"type":"x"}';

receive("paths", [
  "/slack/events?a=/b", "/slack/./events", "/slack/x/../events", "/slack/events/", "/slack//events", "//slack/events", "//", "/slack/events#x",
  "/slack/%65vents", "/slack/%2e/events", "/slack/x/%2E%2E/events", "/slack/events;x", "/SLACK/events", "http://other.example/slack/events", "http://other.example/x",
].map((path) => ({ path, body })));
receive("methods", ["GET", "PUT", "DELETE", "OPTIONS", "PATCH"].map((method) => ({ method, body })));
receive("signatures", [
  ["v0=HASH=more", "TS"], ["v0", "TS"], ["", "TS"], ["=HASH", "TS"], ["v1=HASH", "TS"], ["v0==HASH", "TS"], ["v0=HASH", ""], ["v0=HASH0", "TS"], [" v0=HASH ", " TS "],
].map(([signature, ts]) => ({ body, headers: ["content-type: application/json", `x-slack-signature: ${signature}`, `x-slack-request-timestamp: ${ts}`] })));
receive("timestamps", ["soon", "0", "99999999999", "1e10", "0x7fffffffff", "-1"].map((timestamp) => ({ body, timestamp })));
receive("headers that come twice", [
  { body, headers: ["content-type: application/json", signed[0], signed[0], signed[1]] },
  { body, headers: ["content-type: application/json", signed[0], signed[1], signed[1]] },
  { body: "a=1", headers: [FORM, "content-type: application/json", ...signed] },
  { body, headers: ["content-type: application/json", FORM, ...signed] },
]);
receive("content types", ["application/x-www-form-urlencoded; charset=utf-8", "Application/X-WWW-Form-Urlencoded", "text/plain", ""].flatMap((type) =>
  ["a=1", body].map((b) => ({ body: b, headers: [`content-type: ${type}`, ...signed] }))));
receive("no content type", [{ body, headers: signed }, { body: "a=1", headers: signed }]);
receive("ssl_check in a form", ["ssl_check=1", "ssl_check=0", "ssl_check=", "ssl_check", "ssl_check=&ssl_check="].flatMap((b) => [{ body: b, headers: [FORM] }, { body: b, headers: [FORM, ...signed] }]));
receive("ssl_check in a payload", [1, 0, "", "0", false, null, []].map((ssl_check) => ({ body: json({ ssl_check }) })));
receive("bodies", ["5", '"x"', "[]", "true", "false", "{}", "", " {} ", "{", "\u00e9", '"\\ud83d"'].map((b) => ({ body: b })));
receive("a body of null", [{ body: "null" }]);
receive("a payload of null", [{ body: "payload=null", headers: [FORM, ...signed] }]);
receive("payloads", ["payload={", "payload=", "payload", "payload=%7B%22a%22%3A1%7D&b=2", "payload=1&payload=2", "payload=[1]", "payload=%22x%22"].map((b) => ({ body: b, headers: [FORM, ...signed] })));
receive("url_verification", [{}, { challenge: 5 }, { challenge: null }, { challenge: "\ud83dx" }, { challenge: { a: [1] } }].map((more) => ({ body: json({ type: "url_verification", ...more }) })));

for (const [name, response] of [["nothing", undefined], ["a text", "t\u00e9"], ["an empty text", ""], ["an object", { a: 1 }], ["a list", [1]], ["a number", 5], ["zero", 0], ["null", null]] as [string, unknown][])
  receive(`ack with ${name}`, [{ body }], { response });
receive("ack twice", [{ body }], { acks: 2 });
receive("ack after the time is up", [{ body }], { after: 3600 });
receive("no ack", [{ body }], { acks: 0 });
receive("no ack of a function", [{ body: json({ event: { type: "function_executed" } }) }], { acks: 0 });
receive("a late ack of a function", [{ body: json({ event: { type: "function_executed" } }) }], { after: 3600 });
receive("the app throws", [{ body }], { throwsFirst: true });
receive("the app throws after its ack", [{ body }], { throws: true });
receive("the app throws after the time is up", [{ body }], { throwsFirst: true, after: 3600 });

const draw = random(271828);
const pick = (from: string[]) => from[Math.floor(draw() * from.length)]!;
const pieces = ["a", "b", "=", "=", "&", "&", "+", "%", "%4", "%41", "%zz", "%C3%A9", "%C3", "%ff", "%F0%9F%98%80", "%ED%A0%BD", "é", "😀", "%2B", "%26", ";", "[]", "__proto__", "1", "0", "%00", " "];
receive("random forms", Array.from({ length: 200 }, () => ({ body: Array.from({ length: 1 + Math.floor(draw() * 10) }, () => pick(pieces)).join(""), headers: [FORM, ...signed] })));
receive("a form of many pairs", [{ body: Array.from({ length: 1005 }, (_, i) => `k${i}=${i}`).join("&"), headers: [FORM, ...signed] }]);

const serving = (name: string, steps: string[], plan?: any) => cases.push([`server ${name}`, "serving", { steps, ...(plan && { plan }) }]);
serving("stopped before it started", ["stop", "start", "stop"]);
serving("started twice", ["start", "start", "stop", "stop", "start", "stop"]);
serving("whose port is taken", ["take", "start", "stop", "free", "start", "stop"]);
serving("stopped with an idle connection", ["start", "idle", "stop"]);
serving("stopped with a request under way", ["start", "request", "stop", "start"], { after: 700 });

// ---- the Socket Mode client ---------------------------------------------------

const socket = (name: string, input: any) => cases.push([`socket ${name}`, "socket", input]);
const start = { start: true };
const send = (value: unknown) => ({ send: typeof value === "string" ? value : json(value) });
const envelope = (more: object = {}) => send({ type: "slash_commands", envelope_id: "e", payload: { a: 1 }, ...more });

socket("envelopes", {
  steps: [
    start, envelope(), envelope({ payload: undefined }), envelope({ payload: null }), envelope({ payload: "x" }), envelope({ type: undefined }), envelope({ type: 5 }),
    ...["{", "null", "5", '"x"', "[]", "{}", ""].map(send),
    ...[undefined, null, {}, { event: null }, { event: 5 }, { event: {} }, { event: { type: "hello" } }].map((payload) => envelope({ type: "events_api", payload })),
  ],
});
socket("acks", {
  steps: [start, ...["", "t", {}, { a: { b: [null] } }, null, 5, [1, 2], false, undefined].flatMap((response, i) => [envelope({ envelope_id: i || null }), { ack: i, response }]), envelope({ envelope_id: undefined }), { ack: 9 }],
});
// Short waits: the close must fall well inside the first second, which is what is recorded of it.
socket("an ack after the server asks to reconnect", { steps: [{ ...start, wait: 300 }, { ...envelope(), wait: 60 }, { hold: true, wait: 30 }, { ...send({ type: "disconnect" }), wait: 60 }, { ack: 0, wait: 60 }, { release: true, wait: 150 }] });
socket("an ack while there is no connection", { steps: [start, envelope(), { drop: true }, { ack: 0 }] });
socket("an ack on the next connection", { steps: [start, envelope(), { drop: true, wait: 5400 }, { ack: 0 }] });
// Short waits here too.
socket("an ack after the end", { steps: [start, { ...envelope(), wait: 60 }, { ...envelope(), wait: 60 }, { hold: true, wait: 30 }, { stop: true, wait: 60 }, { ack: 0, wait: 60 }, { release: true, wait: 60 }, { ack: 1, wait: 60 }] });
socket("stopped before hello", { connections: [{ quiet: true }], steps: [start, { stop: true }] });
socket("stopped between two connections before hello", { connections: [{ drop: true }], steps: [start, { stop: true, wait: 6000 }] });
socket("stopped between two connections", { steps: [start, { drop: true }, { stop: true, wait: 6000 }] });
socket("hello on the second connection", { connections: [{ drop: true }], steps: [{ ...start, wait: 5600 }] });
socket("stopped before it started", { steps: [{ stop: true }, start] });
socket("a refusal that is final", { answers: ['{"ok":false,"error":"invalid_auth"}'], steps: [start] });
socket("a refusal that passes", { answers: ['{"ok":false,"error":"internal_error"}'], steps: [{ ...start, wait: 5600 }] });
socket("no url", { answers: ['{"ok":true}'], steps: [{ ...start, wait: 5600 }] });
socket("stopped while it waits to ask again", { answers: ['{"ok":true}'], steps: [start, { stop: true, wait: 5600 }] });
socket("a refusal at the reconnect", { answers: [null, '{"ok":false,"error":"invalid_auth"}'], steps: [start, { drop: true, wait: 5600 }] });
// Longer than the port's WebSocket library takes unless told.
socket("a long envelope", { steps: [start, { big: 17 * 1024 * 1024, wait: 5000 }] });
socket("a server that answers no ping", { silent: true, steps: [{ ...start, wait: 7300 }] });

// ---- the Web API client -------------------------------------------------------

const network = (name: string, input: any) => cases.push([`network ${name}`, "network", input]);
const head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n";
network("refused", { end: "refuse" });
network("ended without an answer", {});
network("reset without an answer", { end: "reset" });
network("ended inside the head", { answer: "HTTP/1.1 200 OK\r\ncontent-" });
network("ended inside the body", { answer: `${head}content-length: 50\r\n\r\n{` });
network("reset inside the body", { answer: `${head}content-length: 50\r\n\r\n{`, end: "reset" });
network("ended inside a chunk", { answer: `${head}transfer-encoding: chunked\r\n\r\nff\r\n{` });
network("answered whole", { answer: `${head}content-length: 11\r\n\r\n{"ok":true}` });
network("answered to its end", { answer: `${head}\r\n{"ok":true}` });
network("redirected", { answer: "HTTP/1.1 302 Found\r\nlocation: /x\r\ncontent-length: 0\r\n\r\n" });
network("limited without a header", { answer: "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\n\r\n" });

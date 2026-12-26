// The inputs of bolt.ts.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export type Case = [name: string, op: "web" | "route", input: any];
export const cases: Case[] = [];

// ---- the Web API client -------------------------------------------------------

const web = (name: string, input: any) => cases.push([`web ${name}`, "web", input]);
const post = (args: unknown, more = {}) => ({ method: "chat.postMessage", args, ...more });
const answer = (body: unknown, more = {}) => ({ body: typeof body === "string" ? body : JSON.stringify(body), ...more });
const limited = (after?: string, more = {}) => ({ status: 429, headers: after === undefined ? {} : { "retry-after": after }, ...more });
const HOUR = 3_600_000;

web("argument kinds", {
  steps: [
    post({ a: "x y+z", b: true, c: false, d: 1.5, e: -0, f: 1e21, g: null, h: undefined, i: [], j: {}, k: [1, "é", null], l: { m: "&=", n: null } }),
    post({}),
    post(undefined),
    post({ "k&=é": "", team_id: "T9", token: "another" }),
    post({ token: "" }),
  ],
});
web("every ASCII character and some beyond", {
  steps: [post({ t: Array.from({ length: 128 }, (_, i) => String.fromCharCode(i)).join("") }), post({ t: "\u0080\u07ff\u0800\ud7ff\ue000\uffff😀" })],
});
web("a lone surrogate inside the text", { steps: [post({ t: "a\ud800b" }), post({ t: "\udc00\ud83d" }), post({ t: ["\ud83d"] })] });
web("a text that ends in half a pair", { steps: [post({ t: "cut \ud83d" }), { advance: HOUR }] });
web("a key that ends in half a pair", { steps: [post({ "k\ud83d": "v" }), { advance: HOUR }] });

const bodies: [string, string][] = [
  ["empty", ""],
  ["text", "upstream down"],
  ["html", "<html>no</html>"],
  ["null", "null"],
  ["number", "5"],
  ["true", "true"],
  ["false", "false"],
  ["string", '"quoted"'],
  ["string of JSON", '"{\\"ok\\":true}"'],
  ["array", "[]"],
  ["no ok", "{}"],
  ["ok null", '{"ok":null,"error":"e"}'],
  ["ok one", '{"ok":1,"ts":"2.2"}'],
  ["ok text", '{"ok":"false"}'],
  ["ok zero", '{"ok":0}'],
  ["error null", '{"ok":false,"error":null}'],
  ["error number", '{"ok":false,"error":12}'],
  ["error object", '{"ok":false,"error":{"a":1}}'],
  ["error array", '{"ok":false,"error":["a",null,2]}'],
  ["error text", '{"ok":false,"error":"channel_not_found","response_metadata":{"messages":["[ERROR] x"]}}'],
  ["byte order mark", '\ufeff{"ok":true}'],
  ["spaces", ' \n{"ok":true} '],
];
for (const [name, body] of bodies) web(`answer ${name}`, { answers: [answer(body)], steps: [post({ a: 1 })] });
for (const status of [201, 204, 302, 400, 404, 500])
  web(`status ${status} once`, { seed: status, answers: [answer("no", { status })], steps: [post({ a: 1 }), { advance: 2500 }] });

for (const [name, socket] of [["the client", false], ["the Socket Mode client", true]] as const) {
  web(`${name} gives up`, { socket, seed: 7, answers: Array(socket ? 16 : 11).fill({ status: 503 }), steps: [post({ a: 1 }), { advance: 2 * HOUR }] });
}
for (const seed of [1, 2, 3, 4, 5, 6])
  web(`the waits between attempts, seed ${seed}`, { seed, answers: Array(11).fill({ fail: "socket hang up" }), steps: [post({ a: 1 }), { advance: 2 * HOUR }] });
web("the error it gives up with is the most frequent", {
  answers: [...Array(5).fill({ status: 500 }), ...Array(4).fill({ fail: "read ECONNRESET" }), { status: 502 }, { status: 503 }],
  steps: [post({ a: 1 }), { advance: 2 * HOUR }],
});
web("of two as frequent the later one", {
  answers: [...Array(4).fill({ status: 500 }), ...Array(3).fill({ status: 502 }), { status: 500 }, { status: 502 }, { status: 502 }, { status: 404 }],
  steps: [post({ a: 1 }), { advance: 2 * HOUR }],
});

for (const after of [undefined, "", "soon", "2.9", " 3", "0", "-1", "1e3", "0x10"])
  web(`retry-after ${after}`, { answers: [limited(after)], steps: [post({ a: 1 }), post({ b: 1 }, {}), { advance: HOUR }] });
web("a 429 holds what is asked for later", { answers: [limited("5")], steps: [post({ a: 1 }), post({ b: 1 }), post({ c: 1 }), { advance: 4999 }, post({ d: 1 }), { advance: 5000 }] });
web("the first of two 429 to end lets the others go", {
  answers: [limited("2"), limited("9")],
  steps: [post({ a: 1 }, { now: true }), post({ b: 1 }), post({ c: 1 }), { advance: 20000 }],
});
web("the later 429 ends first", {
  answers: [limited("9"), limited("2", { after: 10 })],
  steps: [post({ a: 1 }, { now: true }), post({ b: 1 }), { advance: 100 }, post({ c: 1 }), { advance: 20000 }],
});
web("a 429 does not stop what is under way", {
  answers: [answer({ ok: true, n: 1 }, { after: 500 }), limited("3"), answer({ ok: true, n: 2 })],
  steps: [post({ a: 1 }, { now: true }), post({ b: 1 }), post({ c: 1 }), { advance: 10000 }],
});
web("a hundred at a time", {
  answers: Array.from({ length: 104 }, (_, i) => answer({ ok: true, n: i }, { after: 100 + i })),
  steps: [...Array.from({ length: 104 }, (_, i) => post({ i }, { now: true })), { advance: 99 }, { advance: 2 }, { advance: 2000 }],
});

const upload = (more = {}) => ({ upload: { channel_id: "C1", file: "bytes", filename: "a.txt", ...more } });
const slot = answer({ ok: true, upload_url: "https://files.example/u", file_id: "F1" });
web("an upload", { answers: [slot, answer("ok")], steps: [upload({ title: "T", initial_comment: "see", thread_ts: "1.2" })] });
web("an upload without a name or a title", { answers: [slot, answer("ok")], steps: [upload({ filename: "", title: "", initial_comment: "" })] });
web("an upload into no channel", { answers: [slot, answer("ok")], steps: [upload({ channel_id: "", thread_ts: "1.2" })] });
web("an upload of nothing", { answers: [slot, answer("ok")], steps: [upload({ file: "" })] });
web("an upload with undefined options", { answers: [slot, answer("ok")], steps: [upload({ title: undefined, initial_comment: undefined, thread_ts: undefined })] });
for (const [name, body] of [
  ["no url", { ok: true, file_id: "F1" }],
  ["an empty url", { ok: true, upload_url: "", file_id: "F1" }],
  ["neither", { ok: true }],
  ["no id", { ok: true, upload_url: "https://files.example/u" }],
  ["an empty id", { ok: true, upload_url: "https://files.example/u", file_id: "" }],
  ["a refusal", { ok: false, error: "invalid_auth" }],
] as const)
  web(`an upload given ${name}`, { answers: [answer(body), answer("ok")], steps: [upload()] });
web("an upload whose bytes are refused once", { answers: [slot, { status: 500 }, answer("ok")], steps: [upload(), { advance: 5000 }] });
web("an upload not completed", { answers: [slot, answer("ok"), answer({ ok: false, error: "channel_not_found" })], steps: [upload()] });

// ---- Bolt's routing -----------------------------------------------------------

const route = (name: string, input: any) => cases.push([`route ${name}`, "route", input]);

const event = (inner: unknown, more = {}) => ({ type: "event_callback", team_id: "T1", event: inner, ...more });
const base: Record<string, any> = {
  message: event(
    { type: "message", user: "U1", team: "T1", channel: "C1", text: "hello <@UBOT>", ts: "1700000100.0002", thread_ts: "1.2" },
    { authorizations: [{ team_id: "T1", enterprise_id: null, is_enterprise_install: false }] },
  ),
  reaction: event({ type: "reaction_added", user: "U1", reaction: "+1", item: { type: "message", channel: "C1", ts: "1.2" } }),
  click: {
    type: "block_actions",
    actions: [{ action_id: "confirm_000000010000_opt0", block_id: "b" }],
    channel: { id: "C1" },
    user: { id: "U1", team_id: "T1" },
    team: { id: "T1" },
    message: { ts: "1.1" },
    response_url: "https://hooks.example/r",
  },
  command: { command: "/strada-ask", user_id: "U1", team_id: "T1", channel_id: "C1", text: "why", response_url: "https://hooks.example/r", trigger_id: "tr" },
};

for (const name of Object.keys(base)) route(name, { bodies: [base[name]] });
route("a reaction taken back", {
  bodies: [base["reaction"], base["reaction"], event({ ...base["reaction"].event, type: "reaction_removed" }), base["reaction"]],
});

// Every member of a payload gone, or of another kind.
const DELETED = Symbol("deleted");
const kinds: [string, unknown][] = [["deleted", DELETED], ["null", null], ["5", 5], ["false", false], ["empty", ""], ["text", "x"], ["[]", []], ["{}", {}]];
function paths(value: any, at: string[] = []): string[][] {
  if (value === null || typeof value !== "object") return at.length ? [at] : [];
  return [...(at.length ? [at] : []), ...Object.keys(value).flatMap((key) => paths(value[key], [...at, key]))];
}
for (const [name, payload] of Object.entries(base))
  for (const path of paths(payload))
    for (const [kind, value] of kinds) {
      const body = structuredClone(payload);
      const last = path.at(-1)!;
      const holder = path.slice(0, -1).reduce((v, key) => v[key], body);
      if (value !== DELETED) holder[last] = value;
      else if (Array.isArray(holder)) holder.splice(Number(last), 1);
      else delete holder[last];
      route(`${name} with ${path.join(".")} ${kind}`, { bodies: [body] });
    }

for (const [name, more] of [
  ["channel object", { channel: { id: "C2" } }],
  ["channel object without id", { channel: {} }],
  ["channel_id", { channel_id: "C3" }],
  ["channel_id null", { channel_id: null }],
  ["item without channel", { item: {} }],
  ["item channel", { item: { channel: "C4" } }],
  ["item null", { item: null }],
  ["item text", { item: "x" }],
  ["user object", { user: { id: "U1" } }],
  ["subteam null", { user: undefined, subteam: null }],
  ["stranger", { user: "U9" }],
  ["other team", { team: "T9" }],
  ["own message", { user: "UBOT" }],
  ["own bot message", { user: "U1", subtype: "bot_message", bot_id: "BBOT" }],
  ["other bot message", { user: "U1", subtype: "bot_message", bot_id: "B2" }],
  ["bot message without bot id", { user: "U1", subtype: "bot_message" }],
  ["file share", { subtype: "file_share", files: [] }],
  ["files with a null", { files: [null] }],
  ["files with nothing in them", { files: [{}, { id: "F1" }, { id: "F1", name: null }] }],
  ["files that are not a list", { files: { a: 1 } }],
] as const)
  route(`message with ${name}`, { bodies: [event(JSON.parse(JSON.stringify({ ...base["message"].event, ...more })))] });

for (const type of ["app_uninstalled", "tokens_revoked", "function_executed", "member_joined_channel", "app_mention", "message.channels", "error"])
  route(`event ${type}`, { bodies: [event({ type, user: "UBOT", channel: "C1", function_execution_id: "Fx1", inputs: {} })] });
for (const [name, body] of [
  ["options", { type: "block_suggestion", name: "n", user: { id: "U1" }, team: { id: "T1" }, channel: { id: "C1" } }],
  ["options without user", { type: "block_suggestion" }],
  ["dialog", { type: "dialog_submission", callback_id: "confirm_x", user: { id: "U1" }, team: { id: "T1" } }],
  ["step", { type: "workflow_step_edit", user: { id: "U1" }, team: null }],
  ["shortcut", { type: "shortcut", user: { id: "U1", team_id: "T1" } }],
  ["shortcut without user", { type: "shortcut" }],
  ["message action", { type: "message_action", user: { id: "U1" }, team: { id: "T1" }, channel: null }],
  ["view", { type: "view_submission", view: {}, user: { id: "U1" }, team: { id: "T1" } }],
  ["view without view", { type: "view_closed", user: { id: "U1" }, team: { id: "T1" } }],
  ["unknown", { type: "novelty" }],
  ["nothing", {}],
  ["a list", []],
  ["a number", 5],
  ["a text", "x"],
  ["null", null],
  ["command of another app", { ...base["command"], command: "/other" }],
  ["command in capitals", { ...base["command"], command: "/Strada-ask" }],
  ["click on another button", { ...base["click"], actions: [{ action_id: "other" }] }],
  ["click with the name inside", { ...base["click"], actions: [{ action_id: "x confirm_000000010000_opt0" }] }],
  ["click with a line before", { ...base["click"], actions: [{ action_id: "\nconfirm_000000010000_opt1" }] }],
  ["click on two buttons", { ...base["click"], actions: [{ action_id: "other" }, base["click"].actions[0]] }],
  ["click on a function's step", { ...base["click"], function_data: { execution_id: "Fx1", inputs: {} }, bot_access_token: "x" }],
  ["click with enterprise null", { ...base["click"], enterprise: null }],
  ["click from an enterprise", { ...base["click"], enterprise: { id: "E1" }, is_enterprise_install: true }],
  ["response_urls", { ...base["command"], response_url: undefined, response_urls: [{ response_url: "https://hooks.example/s" }] }],
  ["response_urls behind an empty url", { ...base["command"], response_url: "", response_urls: [{ response_url: "https://hooks.example/s" }] }],
  ["response_urls empty", { ...base["command"], response_url: undefined, response_urls: [] }],
  ["response_urls null", { ...base["command"], response_url: undefined, response_urls: null }],
  ["response_urls of null", { ...base["command"], response_url: undefined, response_urls: [null] }],
] as [string, any][])
  route(name, { bodies: [body === null || typeof body !== "object" ? body : JSON.parse(JSON.stringify(body))] });

for (const name of Object.keys(base)) {
  route(`${name} whose ack fails`, { ackFails: "socket gone", bodies: [base[name]] });
  route(`${name} when the token is refused`, { identity: { ok: false, error: "invalid_auth" }, bodies: [base[name]] });
  route(`${name} without bot ids`, { identity: { ok: true }, bodies: [base[name]] });
  route(`${name} with null bot ids`, { identity: { ok: true, user_id: null, bot_id: null }, bodies: [base[name]] });
}
route("click and what the one who asked does next", { next: true, bodies: [base["click"]] });
route("a token refused before any payload", { identity: { ok: false, error: "invalid_auth" }, bodies: [] });
for (const [name, planned] of [
  ["answers 404", [{ status: 404 }]],
  ["answers 204", [{ status: 204, body: "" }]],
  ["cannot be reached", [{ fail: "connect ECONNREFUSED 127.0.0.1:1" }]],
] as const)
  route(`command whose response_url ${name}`, { answers: planned, bodies: [base["command"]] });
route("message whose refusal fails", { answers: [answer({ ok: false, error: "not_in_channel" })], bodies: [event({ ...base["message"].event, user: "U9" })] });
route("click whose update fails", { answers: [answer({ ok: false, error: "message_not_found" })], bodies: [base["click"]] });

// Texts of random units, halves of pairs among them, through a listener and back out.
const draw = random(990417);
for (let i = 0; i < 25; i++) {
  const units = ["a", "\ud83d", "\ude00", "😀", "é", "&", "<", " ", "\n", "%", "+", "\u0000"];
  const text = Array.from({ length: 1 + Math.floor(draw() * 9) }, () => units[Math.floor(draw() * units.length)]).join("");
  route(`command text ${i}`, { bodies: [{ ...base["command"], command: i % 2 ? "/strada-ask" : "/strada-analyze", text: "z".repeat(i % 5 === 0 ? 98 : 0) + text }] });
}

// Records what lies under the channel, with the clock moved by the script: the real
// `@slack/web-api` client on planned answers, and the real Bolt handing payloads of every shape
// to the channel's listeners. No socket is opened: axios is given an adapter that answers.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-channels/W3-CH3/bolt.ts <out>
import crypto from "node:crypto";
import { createRequire, registerHooks, syncBuiltinESMExports } from "node:module";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { advance, drain, events, install, json, log, reset, since } from "../W3-CH1/world.js";
import { cases } from "./bolt-cases.js";

const logger = "data:text/javascript," + encodeURIComponent(`
  const at = (level) => (message, meta) => globalThis.__log(level, message, meta);
  const one = { info: at("info"), warn: at("warn"), error: at("error"), debug: at("debug") };
  export const getLogger = () => one;
  export const getLoggerSafe = () => one;
`);
registerHooks({
  resolve(specifier, context, next) {
    const found = next(specifier, context);
    return found.url.endsWith("/src/utils/logger.ts") ? { url: logger, shortCircuit: true } : found;
  },
});

install();
let drawn = 0;
crypto.randomUUID = (() => {
  if (new Error().stack!.includes("message-queue")) return "queued";
  return `${String(++drawn).padStart(8, "0")}-0000-4000-8000-000000000000`;
}) as never;
syncBuiltinESMExports();
// The channel's intervals play no part here.
globalThis.setInterval = (() => ({})) as never;
// The libraries' own lines.
for (const key of ["debug", "info", "warn", "error"] as const) console[key] = () => {};
for (const key of Object.keys(process.env)) if (/proxy|^SLACK_|^BIND_HOST/i.test(key)) delete process.env[key];

const require = createRequire(import.meta.url);
const bolt = createRequire(require.resolve("@slack/bolt"));
const { WebClient } = bolt("@slack/web-api");
const axios = createRequire(bolt.resolve("@slack/web-api"))("axios");

type Answer = { status?: number; body?: string; headers?: Record<string, string>; after?: number; fail?: string };
let answers: Answer[] = [];

/** Shows the request, then gives the next planned answer. */
async function adapter(config: any): Promise<unknown> {
  const headers = Object.fromEntries(Object.entries(config.headers.toJSON()).map(([k, v]) => [k.toLowerCase(), v]));
  let body = config.data;
  if (typeof body !== "string") body = body.getBuffer().toString("latin1").replaceAll(body.getBoundary(), "BOUNDARY");
  const type = String(headers["content-type"]).replace(/boundary=.*/, "boundary=BOUNDARY");
  const line = `post ${since()} ${config.url} ${headers["authorization"] ?? "-"} ${type} ${body}`;
  log(line.replaceAll("xo" + "xb-invented", "<bot token>"));
  const planned = answers.shift() ?? {};
  if (planned.after) await new Promise((done) => setTimeout(done, planned.after));
  if (planned.fail !== undefined) throw Object.assign(new Error(planned.fail), { request: {} });
  const status = planned.status ?? 200;
  if (!config.validateStatus(status)) throw new Error(`Request failed with status code ${status}`);
  return { status, headers: { "content-type": "application/json", ...planned.headers }, data: planned.body ?? '{"ok":true,"ts":"1.1"}', config, request: { path: "" } };
}
axios.defaults.adapter = adapter;

const failure = (e: any) => json([e?.message ?? String(e), e?.code ?? null, e?.statusCode ?? null]);

// ---- the Web API client -------------------------------------------------------

async function web(input: any): Promise<void> {
  answers = structuredClone(input.answers ?? []);
  Math.random = random(input.seed ?? 1);
  const client = new WebClient("xo" + "xb-invented", input.socket ? { retryConfig: { retries: 100, factor: 1.3 } } : {});
  let n = 0;
  for (const step of input.steps) {
    if (step.advance !== undefined) {
      await advance(step.advance);
      continue;
    }
    const name = `call ${++n}`;
    const done = step.upload
      ? client.files.uploadV2({ ...step.upload, file: Buffer.from(step.upload.file) })
      : client.apiCall(step.method, step.args);
    done.then(
      (r: any) => {
        const { response_metadata: _, ...shown } = r;
        log(`${name} ok ${since()}${step.upload ? "" : ` ${json(shown)}`}`);
      },
      (e: any) => log(`${name} err ${since()} ${failure(e)}`),
    );
    if (!step.now) await drain();
  }
  await drain();
}

// ---- Bolt's routing -----------------------------------------------------------

const receiver = bolt("@slack/bolt/dist/receivers/HTTPReceiver.js").default;
receiver.prototype.start = async () => {};
const { SlackChannel } = await import("../../../../src/channels/slack/app.js");

async function route(input: any): Promise<void> {
  Math.random = () => 0.5;
  drawn = 0;
  answers = [
    { body: json(input.identity ?? { ok: true, user_id: "UBOT", bot_id: "BBOT" }) },
    { body: '{"ok":true,"user_id":"UBOT"}' },
  ];
  const slack: any = new SlackChannel({
    botToken: "xo" + "xb-invented",
    signingSecret: "invented",
    socketMode: false,
    allowedWorkspaces: ["T1"],
    allowedUserIds: ["U1"],
  });
  slack.onMessage(async (m: any) => {
    const time = m.timestamp.getTime();
    // The port's contracts carry text here.
    const shown = (id: unknown) => (id == null ? null : String(id));
    log(`handler ${json([m.chatId, shown(m.conversationId), m.userId, m.text, shown(m.replyTo), Number.isNaN(time) ? "NaN" : time, m.attachments?.length ?? 0])}`);
  });
  slack.setFeedbackHandler({ recordResponse: () => {}, react: (type: string, target: any, user: string) => log(`react ${type} ${json(String(target.chatId))} ${json(String(target.messageRef))} ${user}`) });
  await slack.connect();
  await drain();
  void slack.requestConfirmation({ chatId: "C1", question: "Go?", options: ["Approve", "Deny"] }).then((v: string) => {
    // What the one who asked calls next, behind the update of the buttons.
    if (input.next) void slack.startStreamingMessage("C1");
    setImmediate(() => log(`answer ${v}`));
  });
  await drain();
  // Of the start, only what nobody handled.
  events.splice(0, events.length, ...events.filter((line) => line.startsWith("unhandled")));
  answers = structuredClone(input.answers ?? []);
  for (const body of input.bodies) {
    const ack = async (response: unknown) => {
      log(`ack ${json(response) ?? "undefined"}`);
      if (input.ackFails) throw new Error(input.ackFails);
    };
    slack.app.processEvent({ body: structuredClone(body), ack }).then(
      () => log("processed"),
      (e: Error) => log(`process err ${e.message}`),
    );
    await drain();
  }
}

const record = recorder("sb-channels/W3-CH3");
const runners: Record<string, (input: any) => Promise<void>> = { web, route };
for (const [name, op, input] of cases)
  await record.caseAsync(name, op, input, async () => {
    reset();
    await runners[op]!(input);
    return events;
  });
record.write();

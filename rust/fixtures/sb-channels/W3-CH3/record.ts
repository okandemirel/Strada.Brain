// Records the original's Slack channel in scenarios, with a stand-in for Bolt. What comes back is
// one log of what the channel did: calls out, answers, log calls, results.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-channels/W3-CH3/record.ts <out>
import "./stubs.mjs";
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { advance, drain, events, gates, install, json, log, reset, since } from "../W3-CH1/world.js";
import { scenarios } from "./scenarios.js";
import { heldout } from "./heldout.js";

install();

// The shared queue draws an id for each of its entries, which nothing outside the queue sees; only
// the ids the channel itself puts into Slack's messages are counted.
let drawn = 0;
let queued = 0;
crypto.randomUUID = (() => {
  if (new Error().stack!.includes("message-queue")) return `queue-${++queued}`;
  return `${String(++drawn).padStart(8, "0")}-0000-4000-8000-000000000000`;
}) as never;
syncBuiltinESMExports();

// The shared world moves `setTimeout` only; this channel also runs on intervals. As Node does, an
// interval is armed again after its callback returns.
const intervals = new WeakMap<object, { timer: unknown }>();
globalThis.setInterval = ((fn: () => void, ms: number) => {
  const handle = {};
  const tick = () => {
    fn();
    if (intervals.has(handle)) intervals.get(handle)!.timer = setTimeout(tick, ms);
  };
  intervals.set(handle, { timer: setTimeout(tick, ms) });
  return handle;
}) as never;
globalThis.clearInterval = ((handle: object | null | undefined) => {
  const found = handle && intervals.get(handle);
  if (!found) return;
  clearTimeout(found.timer as never);
  intervals.delete(handle);
}) as never;

const src = "../../../../src";
const { SlackChannel, composeSlackChatId, parseSlackChatId, resolveSlackHttpPort } = await import(`${src}/channels/slack/app.js`);
const blocks = await import(`${src}/channels/slack/blocks.js`);
const format = await import(`${src}/channels/slack/formatters.js`);
const { openGenerateModal } = await import(`${src}/channels/slack/commands.js`);
const { SlackRateLimiter, StreamingRateLimiter } = await import(`${src}/channels/slack/rate-limiter.js`);

type Step = Record<string, any>;
const gate = gates();
const record = recorder("sb-channels/W3-CH3");

/** Logs how a promise ends, whenever that is. */
const watch = (name: string, promise: Promise<unknown>) =>
  void promise.then(
    (value) => log(`${name} ok ${json(value) ?? "undefined"}`),
    (error) => log(`${name} err ${error.message}`),
  );

/** `[piece, times]` is a long text. */
const long = (x: any): any => (Array.isArray(x) && typeof x[1] === "number" ? x[0].repeat(x[1]) : x);

// ---- the stand-in for Bolt ----------------------------------------------------

function thrown(spec: any): Error {
  const error: any = new Error(spec.fail);
  for (const key of ["code", "statusCode", "retryAfter"]) if (spec[key] !== undefined) error[key] = spec[key];
  return error;
}

/** The next planned outcome of a call, by its name. */
function world(input: any) {
  const plans: Record<string, any[]> = structuredClone(input.plans ?? {});
  let ts = 0;
  return async function call(name: string, shown: string): Promise<unknown> {
    log(`${name} ${since()} ${shown}`);
    let spec = plans[name]?.shift();
    if (spec?.hang !== undefined) {
      await gate.wait(spec.hang);
      spec = spec.then;
    }
    if (spec?.fail !== undefined) throw thrown(spec);
    if (spec?.ok !== undefined) return spec.ok;
    if (name === "chat.postMessage") return { ok: true, ts: `1700000000.${String(++ts).padStart(6, "0")}` };
    if (name === "auth.test") return { ok: true, user_id: "UBOT", bot_id: "BBOT" };
    return { ok: true };
  };
}

async function channel(input: any): Promise<void> {
  const call = world(input);
  const api = (name: string) => (args: unknown) => call(name, json(args) ?? "undefined");
  const listeners: Record<string, any> = {};
  const client = {
    auth: { test: api("auth.test") },
    chat: { postMessage: api("chat.postMessage"), postEphemeral: api("chat.postEphemeral"), update: api("chat.update") },
    views: { open: api("views.open") },
    files: {
      uploadV2: (args: any) => call("files.uploadV2", json({ ...args, file: args.file.toString("base64") })),
    },
  };
  (globalThis as any).__app = (options: any) => {
    const { agent: _agent, ...shown } = options;
    log(`new App ${json(shown)}`);
    if (input.appThrows) throw new Error(input.appThrows);
    const register = (name: string) => (fn: any) => {
      log(`register ${name}`);
      listeners[name] = fn;
    };
    return {
      client,
      receiver: input.noStop ? {} : { stop: () => call("stop", "") },
      message: register("message"),
      action: (pattern: RegExp, fn: any) => register(`action ${pattern.source}`)(fn),
      event: (name: string, fn: any) => register(`event ${name}`)(fn),
      command: (name: string, fn: any) => register(`command ${name}`)(fn),
      error: register("error"),
      start: (listen?: unknown) => call("start", json(listen) ?? "undefined"),
    };
  };
  (globalThis as any).__download = async (url: string, options: unknown) => {
    log(`download ${url} ${json(options)}`);
    let spec = input.downloads?.[url];
    if (spec?.hang !== undefined) {
      await gate.wait(spec.hang);
      spec = spec.then;
    }
    if (spec?.fail !== undefined) throw new Error(spec.fail);
    if (!spec) return null;
    const bytes = Buffer.from(spec.data, "base64");
    return { data: bytes, mimeType: spec.mimeType ?? "text/plain", size: bytes.length };
  };

  for (const key of ["SLACK_HTTP_PORT", "BIND_HOST"]) delete process.env[key];
  Object.assign(process.env, input.env ?? {});
  const slack: any = new SlackChannel({ botToken: "xo" + "xb-invented", signingSecret: "invented", appToken: "xa" + "pp-invented", ...input.config });
  if (!input.noFeedback)
    slack.setFeedbackHandler({
      recordResponse: (chat: string, ref: string, a: any) => log(`record ${chat} ${ref} ${a.runId}`),
      react: (type: string, target: any, user: string, source: string) => {
        log(`react ${type} ${json(target)} ${user} ${source}`);
        return true;
      },
    });
  let answers = 0;
  if (!input.noHandler)
    slack.onMessage(async (msg: any) => {
      const files = msg.attachments?.map((f: any) => [f.type, f.name, f.url, f.mimeType, f.size, f.data?.toString("base64") ?? null]);
      const shown = msg.text.length > 80 ? `${msg.text.length}:${msg.text.slice(-80)}` : msg.text;
      const time = msg.timestamp.getTime();
      log(`handler ${json([msg.channelType, msg.chatId, msg.conversationId ?? null, msg.userId, shown, msg.replyTo ?? null, Number.isNaN(time) ? "NaN" : time, files ?? null])}`);
      if (msg.text.startsWith("slow")) await gate.wait(msg.text);
      if (msg.text.startsWith("boom")) throw new Error(msg.text.slice(5) || "handler failed");
      if (msg.text.startsWith("ask")) {
        const chosen = await slack.requestConfirmation({ chatId: msg.chatId, userId: msg.userId, question: msg.text, options: ["Yes", "No"] });
        log(`answer ${++answers} ${chosen}`);
      }
    });

  const say = api("say");
  const ack = api("ack");
  const respond = api("respond");

  for (const step of input.steps as Step[]) {
    const [op, ...a] = step.do as [string, ...any[]];
    if (op === "connect") watch(op, slack.connect());
    else if (op === "disconnect") watch(op, slack.disconnect());
    else if (op === "healthy") log(`healthy ${slack.isHealthy()}`);
    else if (op === "claims") log(`claims ${a[0]} ${slack.claimsChatId(a[0])}`);
    else if (op === "release") gate.release(a[0], a[1]);
    else if (op === "advance") await advance(a[0]);
    else if (op === "message") watch(op, listeners["message"]({ message: a[0], say }));
    else if (op === "action") watch(op, listeners["action confirm_.*"]({ ack, body: a[0], action: a[0].actions[0] }));
    else if (op === "event") watch(`event ${a[0]}`, listeners[`event ${a[0]}`]({ event: a[1], body: a[2] ?? {} }));
    else if (op === "command") watch(op, listeners[`command ${a[0]}`]({ ack, respond, client, body: a[1] }));
    else if (op === "error") watch(op, listeners["error"](new Error(a[0])));
    else if (op === "sendText") watch(op, slack.sendText(a[0], long(a[1])));
    else if (op === "sendMarkdown")
      watch(op, slack.sendMarkdown(a[0], long(a[1]), a[2] ? { responseAttribution: { instinctIds: [], warnedRules: [], runId: a[2] } } : undefined));
    else if (op === "typing") watch(op, slack.sendTypingIndicator(a[0]));
    else if (op === "confirm")
      watch(`confirm ${a[0]}`, slack.requestConfirmation({ chatId: a[0], question: long(a[1]), options: a[2] ?? undefined, userId: a[3] ?? undefined, details: long(a[4]) ?? undefined }));
    else if (op === "modal") watch(op, slack.openModal(a[0], a[1]));
    else if (op === "generateModal") watch(op, openGenerateModal(client as never, a[0], a[1]));
    else if (op === "upload") watch(op, slack.uploadFile(a[0], Buffer.from(a[1], "base64"), a[2], a[3]));
    else if (op === "start") watch(op, slack.startStreamingMessage(a[0]));
    else if (op === "update") watch(op, slack.updateStreamingMessage(a[0], a[1], long(a[2])));
    else if (op === "finalize") watch(op, slack.finalizeStreamingMessage(a[0], a[1], long(a[2])));
    else throw new Error(`unknown step ${op}`);
    if (!step.now) await drain();
  }
  await drain();
}

// ---- the rate limiters --------------------------------------------------------

async function limiter(input: any): Promise<void> {
  const one = new SlackRateLimiter(input.tiers);
  let n = 0;
  for (const step of input.steps as Step[]) {
    if ("acquire" in step) {
      const name = `acquire ${++n}`;
      void one.acquire(step.acquire, step.tier).then(
        () => log(`${name} ok ${since()}`),
        (e) => log(`${name} err ${since()} ${e.message}`),
      );
    } else await advance(step.advance);
    await drain();
  }
}

async function streamLimiter(input: any): Promise<void> {
  const one = new StreamingRateLimiter(input.rate ?? undefined);
  let n = 0;
  for (const step of input.steps as Step[]) {
    if ("should" in step) log(`should ${since()} ${one.shouldUpdate()}`);
    else if ("acquire" in step) {
      const name = `acquire ${++n}`;
      void one.acquire().then(() => log(`${name} ok ${since()}`));
    } else await advance(step.advance);
    await drain();
  }
}

// ---- the pure functions -------------------------------------------------------

const pure: Record<string, (input: any) => unknown> = {
  mrkdwn: (i) => format.formatToSlackMrkdwn(long(i.text)),
  truncate: (i) => format.truncateForSlack(long(i.text)),
  escape: (i) => format.escapeSlackText(long(i.text)),
  help: (i) => blocks.createHelpBlocks(i.name ?? undefined),
  confirmation: (i) => blocks.createConfirmationBlocks(long(i.question), long(i.details) ?? undefined, i.prefix, i.options ?? undefined),
  processing: (i) => blocks.createProcessingBlock(long(i.text)),
  streaming: (i) => blocks.createStreamingBlock(long(i.text)),
  modal: (i) => blocks.createModalView(long(i.title), Array.from({ length: i.blocks }, (_, n) => ({ type: "divider", block_id: `b${n}` })), i.submit ?? undefined, i.callback),
  textInput: (i) => blocks.createTextInput(i.id, long(i.label), long(i.placeholder) ?? undefined, i.multiline ?? undefined, i.initial ?? undefined, i.required ?? undefined),
  split: (i) => blocks.splitLongText(long(i.text), i.max ?? undefined),
  compose: (i) => composeSlackChatId(i.channel, i.thread ?? undefined),
  parse: (i) => parseSlackChatId(i.id),
  port: (i) => resolveSlackHttpPort(i.raw === null ? {} : { SLACK_HTTP_PORT: i.raw }),
};

// ---- run ----------------------------------------------------------------------

const runners: Record<string, (input: any) => Promise<void>> = { channel, limiter, streamLimiter };
const cases = process.env.SB_SEED === undefined ? scenarios : heldout(Number(process.env.SB_SEED));

for (const [name, op, input] of cases) {
  if (pure[op]) record.case(name, op, input, () => pure[op]!(input));
  else
    await record.caseAsync(name, op, input, async () => {
      reset();
      drawn = 0;
      gate.reset();
      await runners[op]!(input);
      await drain();
      return events;
    });
}
record.write();

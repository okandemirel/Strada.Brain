// Records the original's channels in scenarios. Every scenario is a list of steps; what comes
// back is one log of what the channel did: calls out, lines written, log calls, results.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-channels/W3-CH1/record.ts <out>
import "./stubs.mjs";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { advance, drain, events, gates, install, json, log, reset, since, turn } from "./world.js";
import { scenarios } from "./scenarios.js";
import { heldout } from "./heldout.js";

install();

const src = "../../../../src";
const { chunkText } = await import(`${src}/channels/chunk-text.js`);
const { npmCheckInvocation } = await import(`${src}/channels/npm-check-command.js`);
const { StreamingBuffer } = await import(`${src}/channels/streaming-buffer.js`);
const { MessageQueue } = await import(`${src}/channels/message-queue.js`);
const { HubOwnerStore } = await import(`${src}/channels/hub/owner-store.js`);
const { HubChannel } = await import(`${src}/channels/hub/hub-channel.js`);
const { CLIChannel } = await import(`${src}/channels/cli/repl.js`);
const { TelegramChannel } = await import(`${src}/channels/telegram/bot.js`);
const { AuthManager } = await import(`${src}/security/auth.js`);
const require = createRequire(import.meta.url);
const Database = require("better-sqlite3");
const { Bot } = require("grammy");

type Step = Record<string, any>;
const gate = gates();
const record = recorder("sb-channels/W3-CH1");

/** Logs how a promise ends, whenever that is. */
const watch = (name: string, promise: Promise<unknown>) =>
  void promise.then(
    (value) => log(`${name} ok ${json(value) ?? "undefined"}`),
    (error) => log(`${name} err ${error.message}`),
  );

// ---- streaming buffer -------------------------------------------------------

async function buffer(input: any): Promise<void> {
  // A stand-in that waits is an `async` function that awaits, as the replay's futures are.
  const flush = (label: string) => async (text: string) => {
    log(`${label} ${since()} ${json(text)}`);
    if (text.startsWith("bad")) throw new Error("flush failed");
    if (text.startsWith("slow")) await gate.wait(text);
  };
  const b = new StreamingBuffer({
    throttleMs: input.throttle,
    onFlush: flush("flush"),
    ...(input.finalize ? { onFinalize: flush("final") } : {}),
    unref: true,
  });
  let n = 0;
  for (const step of input.steps as Step[]) {
    if ("update" in step) watch(`update${++n}`, b.update(step.update));
    else if ("finalize" in step) watch(`finalize${++n}`, b.finalize(step.finalize));
    else if ("disconnect" in step) b.clearOnDisconnect();
    else if ("release" in step) gate.release(step.release, step.fail);
    else if ("advance" in step) await advance(step.advance);
    if (!step.now) await drain();
  }
}

// ---- message queue ----------------------------------------------------------

async function queue(input: any): Promise<void> {
  const plans: Record<string, string[]> = structuredClone(input.plans ?? {});
  let connected = true;
  const q = new MessageQueue<string>({
    ...input.options,
    processItem: async (item: string) => {
      const plan = plans[item]?.shift() ?? "ok";
      log(`process ${since()} ${item} ${plan}`);
      if (plan === "hang") await gate.wait(item);
      else if (plan !== "ok") throw new Error(plan);
      return `sent ${item}`;
    },
    isRateLimitError: (e: Error) => e.message.startsWith("rate"),
    extractRetryAfter: (e: Error) => (e.message.includes(":") ? Number(e.message.split(":")[1]) : null),
    ...(input.isConnected ? { isConnected: () => connected } : {}),
  });
  const state = () =>
    log(`state ${q.size} ${q.timerMap.size} ${json(q.entries.map((e: any) => [e.item, e.retries, e.retryAfter === undefined ? null : e.retryAfter - 1_700_000_000_000]))}`);
  for (const step of input.steps as Step[]) {
    if ("enqueue" in step) watch(`item ${step.enqueue}`, q.enqueue(step.enqueue, step.priority));
    else if ("process" in step) watch("process", q.processQueue());
    else if ("advance" in step) await advance(step.advance);
    else if ("release" in step) gate.release(step.release, step.fail);
    else if ("rejectAll" in step) q.rejectAll(step.rejectAll);
    else if ("rejectTimers" in step) q.rejectRetryTimers(step.rejectTimers);
    else if ("disconnect" in step) connected = false;
    if (!step.now) await drain();
    state();
  }
}

// ---- owner store and hub ----------------------------------------------------

function folder(): string {
  return mkdtempSync(join(tmpdir(), "ch1-"));
}

function rows(path: string): unknown {
  if (!existsSync(path)) return null;
  const db = new Database(path, { readonly: true });
  try {
    return db
      .prepare("SELECT chat_id, channel_type, updated_at - 1700000000000 AS at FROM hub_owners ORDER BY rowid")
      .raw()
      .all();
  } finally {
    db.close();
  }
}

async function store(input: any): Promise<void> {
  const dir = folder();
  const path = join(dir, "nested", "hub-owners.db");
  if (input.legacy !== undefined) {
    mkdirSync(join(dir, "nested"));
    writeFileSync(join(dir, "nested", "hub-owners.json"), input.legacy);
  }
  if (input.schema !== undefined) {
    mkdirSync(join(dir, "nested"), { recursive: true });
    const db = new Database(path);
    db.exec(input.schema);
    db.close();
  }
  const stores = new Map<string, any>();
  const open = (name: string) => stores.get(name) ?? stores.set(name, new HubOwnerStore(path)).get(name);
  open("a");
  for (const step of input.steps as Step[]) {
    const s = open(step.store ?? "a");
    if ("bind" in step) s.bind(step.bind[0], step.bind[1]);
    else if ("prune" in step) log(`prune ${s.prune(1_700_000_000_000 + step.prune[0], step.prune[1])}`);
    else if ("load" in step) log(`load ${json(s.loadEntries().map((e: any) => [e.chatId, e.channelType, e.updatedAt - 1_700_000_000_000]))}`);
    else if ("close" in step) s.close();
    else if ("advance" in step) await advance(step.advance);
  }
  if (input.schema === undefined) log(`rows ${json(rows(path))}`);
  events.forEach((line, i) => (events[i] = line.replaceAll(dir, "<dir>")));
  log(`legacy ${existsSync(join(dir, "nested", "hub-owners.json"))} ${existsSync(join(dir, "nested", "hub-owners.json.migrated"))}`);
}

/** A hub member with the capabilities its spec names. */
function member(spec: any) {
  const has = (cap: string) => spec.caps.includes(cap);
  const call = (name: string, ...args: unknown[]) => log(`${spec.name}.${name} ${json(args)}`);
  const sends = (name: string) => (...args: unknown[]) => {
    call(name, ...args);
    return Promise.resolve();
  };
  const m: Record<string, any> = {
    name: spec.name,
    handler: undefined as undefined | ((msg: unknown) => Promise<void>),
    connect: () => {
      call("connect");
      return spec.connectFails ? Promise.reject(new Error(spec.connectFails)) : Promise.resolve();
    },
    disconnect: () => {
      call("disconnect");
      return spec.disconnectFails ? Promise.reject(new Error(spec.disconnectFails)) : Promise.resolve();
    },
    isHealthy: () => !spec.unhealthy,
    onMessage(handler: (msg: unknown) => Promise<void>) {
      m.handler = handler;
    },
    sendText: sends("sendText"),
    sendMarkdown: sends("sendMarkdown"),
  };
  if (spec.claims) m.claimsChatId = (id: string) => (spec.claims === "digits" ? /^\d+$/.test(id) : id.startsWith(spec.claims));
  for (const name of ["sendSystemMessage", "sendTypingIndicator", "sendAttachment", "updateStreamingMessage", "finalizeStreamingMessage", "editMessage", "broadcastBuildStatus"]) {
    if (has(name)) m[name] = sends(name);
  }
  if (has("sendTypingStop")) m.sendTypingStop = (id: string) => call("sendTypingStop", id);
  if (has("broadcastRaw")) m.broadcastRaw = (text: string) => call("broadcastRaw", text);
  if (has("sendMarkdownDelivered"))
    m.sendMarkdownDelivered = (...args: unknown[]) => {
      call("sendMarkdownDelivered", ...args);
      return Promise.resolve(false);
    };
  if (has("startStreamingMessage"))
    m.startStreamingMessage = (id: string) => {
      call("startStreamingMessage", id);
      return Promise.resolve(`${spec.name}-stream`);
    };
  if (has("requestConfirmation"))
    m.requestConfirmation = (req: any) => {
      call("requestConfirmation", req.chatId, req.question);
      return Promise.resolve(`${spec.name}-yes`);
    };
  return m;
}

async function hub(input: any): Promise<void> {
  const path = join(folder(), "hub-owners.db");
  let members: any[] = [];
  let current: any;
  let stores: any[] = [];
  const build = (specs: any[], memory: boolean) => {
    members = specs.map(member);
    const ownerStore = memory ? null : new HubOwnerStore(path);
    if (ownerStore) stores.push(ownerStore);
    current = new HubChannel(members as never, { ownerStore: ownerStore as never });
    current.onMessage((msg: any) => {
      log(`handled ${msg.channelType} ${msg.chatId}`);
      return msg.chatId.startsWith("boom") ? Promise.reject(new Error("handler failed")) : Promise.resolve();
    });
  };
  try {
    build(input.members, input.memory ?? false);
  } catch (error) {
    log(`new err ${(error as Error).message} ${(error as any).code}`);
    return;
  }
  const names = () => log(`owners ${json([...current.ownerNames()])}`);
  for (const step of input.steps as Step[]) {
    const [op, ...a] = step.do as [string, ...any[]];
    try {
      if (op === "inbound") {
        const m = members.find((x) => x.name === a[0]);
        watch("inbound", m.handler({ channelType: a[0], chatId: a[1], userId: "u", text: "t" }));
      } else if (op === "bindOwner") log(`bind ${current.bindOwner(a[0], a[1])}`);
      else if (op === "ownerOf") log(`ownerOf ${current.ownerOf(a[0]).name}`);
      else if (op === "claims") log(`claims ${current.claimsChatId(a[0])}`);
      else if (op === "canConfirm") log(`can ${current.canRequestConfirmation(a[0])}`);
      else if (op === "names") names();
      else if (op === "health") log(`health ${current.isHealthy()} ${json(current.memberHealth())}`);
      else if (op === "advance") await advance(a[0]);
      else if (op === "restart") build(a[0] ?? input.members, false);
      else if (op === "rows") log(`rows ${json(rows(path))}`);
      else if (op === "name") log(`name ${current.name}`);
      else if (op === "typingStop") current.sendTypingStop(a[0]);
      else if (op === "broadcastRaw") current.broadcastRaw(a[0]);
      else if (op === "confirm") watch(op, current.requestConfirmation({ chatId: a[0], question: a[1], options: ["y"] }));
      else watch(op, current[op](...a.map((x) => (x === null ? undefined : x))));
    } catch (error) {
      log(`${op} threw ${(error as Error).message}`);
    }
    if (!step.now) await drain();
  }
  await drain();
  stores.forEach((s) => s.close());
}

// ---- CLI ----------------------------------------------------------------------

async function cli(input: any): Promise<void> {
  const original = { log: console.log, error: console.error, write: process.stdout.write, kill: process.kill };
  const readline = require("node:readline");
  const createInterface = readline.createInterface;
  let handlers: Record<string, (line?: string) => void> = {};
  readline.createInterface = () => ({
    on: (event: string, handler: (line?: string) => void) => void (handlers[event] = handler),
    close: () => log("rl close"),
    prompt: () => log("rl prompt"),
    setPrompt: (p: string) => log(`rl setPrompt ${json(p)}`),
  });
  (await import("node:module")).syncBuiltinESMExports();
  console.log = (...args: unknown[]) => log(`out ${json(args.length ? args.join(" ") : "")}`);
  console.error = (...args: unknown[]) => log(`errout ${json(args.join(" "))}`);
  process.stdout.write = ((text: string) => (log(`write ${json(text)}`), true)) as never;
  process.kill = (() => (log("kill SIGINT"), true)) as never;
  const listener = () => log("SIGINT listener");
  if (input.listener) process.on("SIGINT", listener);
  try {
    const channel = new CLIChannel();
    channel.setFeedbackHandler({
      recordResponse: (chat: string, ref: string, a: any) => log(`record ${chat} ${ref.replace(/-\d{13}-/, "-T-")} ${a.runId}`),
      react: (type: string, target: any, user: string, source: string) => {
        log(`react ${type} ${json(target)} ${user} ${source}`);
        return input.react ?? true;
      },
    });
    if (!input.noHandler)
      channel.onMessage(async (msg: any) => {
        log(`handler ${json([msg.channelType, msg.chatId, msg.userId, msg.text.length > 80 ? msg.text.slice(-120) : msg.text])}`);
        if (msg.text.startsWith("slow")) await gate.wait(msg.text);
        else if (msg.text.startsWith("boom")) throw new Error("handler failed");
      });
    for (const step of input.steps as Step[]) {
      const [op, ...a] = step.do as [string, ...any[]];
      if (op === "connect") watch("connect", channel.connect());
      else if (op === "disconnect") watch("disconnect", channel.disconnect());
      else if (op === "line") handlers.line?.(a[1] ? a[0].repeat(a[1]) : a[0]);
      else if (op === "close") handlers.close?.();
      else if (op === "release") gate.release(a[0], a[1]);
      else if (op === "advance") await advance(a[0]);
      else if (op === "healthy") log(`healthy ${channel.isHealthy()}`);
      else if (op === "claims") log(`claims ${channel.claimsChatId(a[0])}`);
      else if (op === "sendText") watch(op, channel.sendText("cli-local", a[0]));
      else if (op === "sendMarkdown")
        watch(op, channel.sendMarkdown("cli-local", a[0], a[1] ? { responseAttribution: { instinctIds: [], warnedRules: [], runId: a[1] } } : undefined));
      else if (op === "confirm")
        watch(`confirm ${a[0]}`, channel.requestConfirmation({ chatId: "cli-local", question: a[0], options: a[1], details: a[2] }));
      else if (op === "start") watch(op, channel.startStreamingMessage("cli-local"));
      else if (op === "update") watch(op, channel.updateStreamingMessage("cli-local", "cli-stream", a[0]));
      else if (op === "finalize") watch(op, channel.finalizeStreamingMessage("cli-local", "cli-stream", a[0]));
      if (!step.now) await drain();
    }
    await drain();
  } finally {
    process.removeListener("SIGINT", listener);
    Object.assign(console, { log: original.log, error: original.error });
    process.stdout.write = original.write;
    process.kill = original.kill;
    readline.createInterface = createInterface;
  }
}

// ---- Telegram -----------------------------------------------------------------

async function telegram(input: any): Promise<void> {
  const scripts: Record<string, any[]> = structuredClone(input.responses ?? {});
  const updates: any[] = [];
  let wake: (() => void) | undefined;
  let nextMessage = 100;
  let nextUpdate = 1;

  const answer = async (method: string, payload: any, signal: AbortSignal | undefined) => {
    const scripted = scripts[method]?.shift();
    if (scripted !== undefined && scripted !== null) {
      if (scripted === "netfail") throw new Error("socket hang up");
      if (scripted === "hang") return new Promise(() => {});
      return scripted;
    }
    const ok = (result: unknown) => ({ ok: true, result });
    switch (method) {
      case "getMe":
        return ok({ id: 1, is_bot: true, first_name: "Strada", username: "strada_test_bot" });
      case "getUpdates": {
        for (;;) {
          const ready = updates.filter((u) => u.update_id >= payload.offset);
          if (ready.length || payload.limit === 1) return ok(ready.slice(0, payload.limit ?? 100));
          await new Promise<void>((resolve, reject) => {
            wake = resolve;
            signal?.addEventListener("abort", () => reject(new Error("aborted")));
          });
        }
      }
      case "sendMessage":
        return ok({ message_id: nextMessage++, chat: { id: payload.chat_id } });
      case "getFile":
        return ok({ file_id: payload.file_id, file_path: input.paths?.[payload.file_id] ?? undefined });
      default:
        return ok(true);
    }
  };
  const fetch = async (url: string, init: any) => {
    const method = url.split("/").pop()!;
    log(`api ${method} ${init.body}`);
    if (!url.startsWith("https://api.telegram.org/bot123:T/")) log(`url ${url}`);
    if (init.headers["content-type"] !== "application/json" || init.method !== "POST") log(`headers ${json(init.headers)}`);
    // An answer from the network is never ready before the next turn of the loop.
    await turn();
    const body = await answer(method, JSON.parse(init.body), init.signal);
    return { json: async () => (typeof body === "string" ? JSON.parse(body) : body) };
  };
  globalThis.__download = async (asked: string) => {
    // As `fetch` reads an address: half a surrogate pair is replaced.
    const url = asked.toWellFormed();
    log(`download ${url}`);
    await turn();
    const spec = input.files?.[url.split("/file/bot123:T/")[1]!];
    if (spec === undefined) return null;
    if (spec.fail) throw new Error(spec.fail);
    const data = Buffer.from(spec.data, "base64");
    return { data, mimeType: spec.mimeType, size: spec.size ?? data.length };
  };

  const channel: any = new TelegramChannel("123:T", new AuthManager([123, 456]), input.rate);
  channel.bot = new Bot("123:T", { client: { fetch: fetch as never } });
  channel.setupMiddleware();
  channel.setupHandlers();
  channel.setFeedbackHandler(
    input.noFeedback
      ? null
      : {
          recordResponse: (chat: string, ref: string, a: any) => log(`record ${chat} ${ref} ${a.runId}`),
          react: (type: string, target: any, user: string, source: string) => {
            log(`react ${type} ${json(target)} ${user} ${source}`);
            return input.react ?? true;
          },
        },
  );
  let prompts = 0;
  if (!input.noHandler)
    channel.onMessage(async (msg: any) => {
      const files = msg.attachments?.map((f: any) => [f.type, f.name, f.mimeType, f.size, f.data.toString("base64")]);
      log(`handler ${json([msg.channelType, msg.chatId, msg.userId, msg.text.length > 80 ? msg.text.slice(-120) : msg.text, msg.replyTo ?? null, msg.timestamp.getTime(), files ?? null])}`);
      if (msg.text.startsWith("slow")) await gate.wait(msg.text);
      if (msg.text.startsWith("boom")) throw new Error(msg.text.slice(5) || "handler failed");
      if (msg.text.startsWith("ask")) {
        const chosen = await channel.requestConfirmation({ chatId: msg.chatId, userId: msg.userId, question: msg.text, options: ["Yes", "No"] });
        log(`answer ${++prompts} ${chosen}`);
      }
    });

  for (const step of input.steps as Step[]) {
    const [op, ...a] = step.do as [string, ...any[]];
    const text = (x: any) => (Array.isArray(x) ? x[0].repeat(x[1]) : x);
    if (op === "connect") watch("connect", channel.connect());
    else if (op === "disconnect") watch("disconnect", channel.disconnect());
    else if (op === "healthy") log(`healthy ${channel.isHealthy()}`);
    else if (op === "claims") log(`claims ${a[0]} ${channel.claimsChatId(a[0])}`);
    else if (op === "push") {
      for (const update of a) updates.push({ update_id: nextUpdate++, ...update });
      wake?.();
    } else if (op === "release") gate.release(a[0], a[1]);
    else if (op === "advance") await advance(a[0]);
    else if (op === "sendText") watch(op, channel.sendText(a[0], text(a[1])));
    else if (op === "sendMarkdown")
      watch(op, channel.sendMarkdown(a[0], text(a[1]), a[2] ? { responseAttribution: { instinctIds: [], warnedRules: [], runId: a[2] } } : undefined));
    else if (op === "typing") watch(op, channel.sendTypingIndicator(a[0]));
    else if (op === "confirm")
      watch(`confirm ${a[0]}`, channel.requestConfirmation({ chatId: a[0], question: text(a[1]), options: a[2], userId: a[3] ?? undefined, details: a[4] ?? undefined }));
    else if (op === "start") watch(op, channel.startStreamingMessage(a[0]));
    else if (op === "update") watch(op, channel.updateStreamingMessage(a[0], a[1], text(a[2])));
    else if (op === "finalize") watch(op, channel.finalizeStreamingMessage(a[0], a[1], text(a[2])));
    if (!step.now) await drain();
  }
  await drain();
}

// ---- run ----------------------------------------------------------------------

const scenarioRunners: Record<string, (input: any) => Promise<void>> = { buffer, queue, store, hub, cli, telegram };
// `record-names.ts` runs its own cases.
const own: typeof scenarios | undefined = (globalThis as any).ownCases;
const cases = own ?? (process.env.SB_SEED === undefined ? scenarios : heldout(Number(process.env.SB_SEED)));

for (const [name, op, input] of cases) {
  if (op === "chunk") record.case(name, op, input, () => chunkText(input.text, input.max));
  else if (op === "npm") record.case(name, op, input, () => npmCheckInvocation(input.type, input.platform));
  else {
    await record.caseAsync(name, op, input, async () => {
      reset();
      gate.reset();
      await scenarioRunners[op]!(input);
      await drain();
      return events;
    });
  }
}
record.write();

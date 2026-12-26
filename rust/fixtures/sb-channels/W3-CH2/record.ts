// Records the original's Discord channel in scenarios. A scenario is a channel and a list of
// steps; what comes back is one log of what the channel did: calls out, log lines, results.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-channels/W3-CH2/record.ts <out>
import "./stubs.mjs";
import { createRequire } from "node:module";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { advance, drain, events, gates, install, json, log, reset, since } from "./world.js";
import { scenarios } from "./scenarios.js";
import { heldout } from "./heldout.js";

install();

const src = "../../../../src";
const require = createRequire(import.meta.url);
const d = require("discord.js");
const gate = gates();

let client: any;
let world: any;

const fail = (spec: any) => {
  if (typeof spec === "string") return new Error(spec);
  const error: any = new Error(spec.message);
  if (spec.status !== undefined) error.status = spec.status;
  if (spec.retryAfter !== undefined) error.retryAfter = spec.retryAfter;
  return error;
};

/** One call of the stand-in: the next step of its plan. */
async function op(key: string): Promise<void> {
  const next = world.plans[key]?.shift();
  if (next === undefined || next === "ok") return;
  if (next === "hang") return gate.wait(key);
  throw fail(next);
}

let messages = 0;
function sentMessage() {
  const id = `m${++messages}`;
  return {
    id,
    edit: async (content: string) => {
      log(`edit ${id} ${json(content)}`);
      await op(`edit:${id}`);
    },
  };
}

function channel(id: string, kind: string) {
  const fields: Record<string, unknown> = {
    isTextBased: () => kind !== "nontext",
    send: async (payload: unknown) => {
      log(`send ${id} ${json(payload)}`);
      await op(`send:${id}`);
      return sentMessage();
    },
  };
  if (kind !== "nontext") {
    fields.sendTyping = async () => {
      log(`typing ${id}`);
      await op(`typing:${id}`);
    };
  }
  if (kind === "text") {
    fields.threads = {
      create: async (options: unknown) => {
        log(`thread ${id} ${json(options)}`);
        await op(`thread:${id}`);
        return { id: `t-${id}` };
      },
    };
  }
  const base = Object.create(kind === "thread" ? d.ThreadChannel.prototype : Object.prototype);
  for (const [name, value] of Object.entries(fields)) Object.defineProperty(base, name, { value });
  return base;
}

(globalThis as any).__client = (options: any) => {
  log(`new ${json({
    intents: options.intents.reduce((a: number, b: number) => a + b, 0),
    partials: options.partials,
    allowedMentions: options.allowedMentions,
  })}`);
  const listeners: Record<string, (...args: any[]) => unknown> = {};
  client = {
    listeners,
    on: (name: string, fn: (...args: any[]) => unknown) => void (listeners[name] = fn),
    login: async (token: string) => {
      log(`login ${token}`);
      await op("login");
      client.user = world.user;
    },
    destroy: async () => {
      log("destroy");
      await op("destroy");
    },
    isReady: () => world.ready,
    user: null,
    ws: { get ping() { return world.ping; } },
    channels: {
      fetch: async (id: string) => {
        log(`fetch ${id}`);
        await op(`fetch:${id}`);
        const kind = world.channels[id];
        if (kind === undefined) throw new Error("Unknown Channel");
        return kind === "missing" ? null : channel(id, kind);
      },
    },
  };
  return client;
};

(globalThis as any).__rest = (options: any) => {
  const rest = {
    setToken(token: string) {
      log(`rest ${options.version} ${token}`);
      return rest;
    },
    put: async (route: string, request: { body: unknown }) => {
      log(`put ${route} ${json(request.body)}`);
      await op("put");
    },
  };
  return rest;
};

(globalThis as any).__download = async (url: string) => {
  log(`download ${url}`);
  await op(`download:${url}`);
  const found = world.downloads[url];
  if (!found) return null;
  const bytes = Buffer.from(found.data, "base64");
  return { data: bytes, mimeType: found.mimeType, size: bytes.length };
};

const { DiscordChannel } = await import(`${src}/channels/discord/bot.js`);
const commands = await import(`${src}/channels/discord/commands.js`);
const formatters = await import(`${src}/channels/discord/formatters.js`);
const { DiscordRateLimiter } = await import(`${src}/channels/discord/rate-limiter.js`);
const { AuthManager } = await import(`${src}/security/auth.js`);
const record = recorder("sb-channels/W3-CH2");

/** Logs how a promise ends, whenever that is. */
const watch = (name: string, promise: Promise<unknown>) =>
  void promise.then(
    (value) => log(`${name} ok ${json(value) ?? "undefined"}`),
    (error) => log(`${name} err ${error.message}`),
  );

const incoming = (msg: any) =>
  json({
    channelType: msg.channelType,
    chatId: msg.chatId,
    replyToken: msg.replyToken,
    userId: msg.userId,
    text: msg.text,
    attachments: msg.attachments?.map((a: any) => ({
      type: a.type,
      name: a.name,
      url: a.url,
      mimeType: a.mimeType,
      size: a.size,
      data: a.data?.toString("base64"),
    })),
    replyTo: msg.replyTo,
    timestamp: msg.timestamp.getTime() - 1_700_000_000_000,
  });

const member = (roles: any) => (roles === undefined || roles === null ? null : { roles: { cache: new Map(roles.map((r: string) => [r, { id: r }])) } });

function deliver(channelUnderTest: any, n: number, step: any[]): void {
  const [kind, a, b, c] = step;
  const listeners = client.listeners;
  switch (kind) {
    case "message": {
      const reply = async (content: unknown) => {
        log(`reply ${a.id} ${json(content)}`);
        await op(`reply:${a.id}`);
      };
      const text: Record<string, unknown> = {
        author: { bot: a.bot ?? false, id: a.author },
        member: member(a.roles),
        content: a.content,
        channelId: a.channel,
        attachments: new Map((a.attachments ?? []).map((x: any, i: number) => [String(i), x])),
        reference: a.reference === undefined ? null : { messageId: a.reference },
        createdAt: new Date(1_700_000_000_000 + (a.at ?? 0)),
        reply,
        channel: {
          isTextBased: () => a.textBased ?? true,
          ...(a.noTyping
            ? {}
            : {
                sendTyping: async () => {
                  log(`typing ${a.channel}`);
                  await op(`typing:${a.channel}`);
                },
              }),
        },
      };
      void listeners.messageCreate!(text);
      return;
    }
    case "interaction": {
      const answer = (name: string) => async (payload?: unknown) => {
        log(`${name} ${a.id}${payload === undefined ? "" : " " + json(payload)}`);
        await op(`${name}:${a.id}`);
      };
      void listeners.interactionCreate!({
        id: a.id,
        channelId: a.channel,
        user: { id: a.user },
        member: member(a.roles),
        customId: a.customId,
        commandName: a.command,
        options: new d.CommandInteractionOptionResolver({}, a.options ?? []),
        isButton: () => a.type === "button",
        isChatInputCommand: () => a.type === "chat",
        reply: answer("ireply"),
        deferReply: answer("idefer"),
        editReply: answer("iedit"),
        update: answer("iupdate"),
      });
      return;
    }
    case "reaction": {
      const cached = new Map(Object.entries(a.cached ?? {}).map(([id, roles]) => [id, member(roles)]));
      const guild = a.guild
        ? {
            members: {
              cache: cached,
              fetch: async (id: string) => {
                log(`member ${id}`);
                await op(`member:${id}`);
                const roles = a.members?.[id];
                if (!roles) throw new Error("Unknown Member");
                return member(roles);
              },
            },
          }
        : null;
      const reaction = {
        partial: a.partial ?? false,
        fetch: async () => {
          log(`reaction.fetch ${a.message}`);
          await op(`reaction.fetch:${a.message}`);
        },
        emoji: { name: a.emoji },
        message: { id: a.message, channelId: a.channel, guild },
      };
      void listeners.messageReactionAdd!(reaction, { id: a.user, bot: a.bot ?? false });
      return;
    }
    case "ready": return void listeners.clientReady!();
    case "error": return void listeners.error!(new Error(a));
    case "warn": return void listeners.warn!(a);
    case "shardDisconnect": return void listeners.shardDisconnect!(a === null ? {} : { code: a }, b);
    case "shardReconnecting": return void listeners.shardReconnecting!(a);
    case "shardResume": return void listeners.shardResume!(a, b);
    case "invalidated": return void listeners.invalidated!();
  }
}

async function scenario(input: any): Promise<string[]> {
  reset();
  gate.reset();
  messages = 0;
  world = {
    plans: structuredClone(input.plans ?? {}),
    channels: input.channels ?? { c1: "text" },
    user: input.user === undefined ? { id: "app1", tag: "Bot#1" } : input.user,
    ping: input.ping ?? 50,
    ready: input.ready ?? true,
    downloads: input.downloads ?? {},
  };
  const auth = new AuthManager([], {
    allowedDiscordIds: new Set(input.auth?.ids ?? ["u1", "u2"]),
    allowedDiscordRoles: new Set(input.auth?.roles ?? ["r1"]),
  });
  const bot = new DiscordChannel("tok", auth, {
    ...(input.guildId === undefined ? {} : { guildId: input.guildId }),
    ...(input.commands ? { slashCommands: commands.getDefaultSlashCommands() } : {}),
  });
  const handlerPlan: string[] = [...(input.handler ?? [])];
  if (!input.noHandler) {
    bot.onMessage(async (msg: any) => {
      log(`handler ${incoming(msg)}`);
      const next = handlerPlan.shift() ?? "ok";
      const [what, rest] = [next.slice(0, next.indexOf(":") < 0 ? next.length : next.indexOf(":")), next.slice(next.indexOf(":") + 1)];
      if (what === "throw") throw new Error(rest);
      if (what === "send") await bot.sendText(msg.chatId, rest);
      if (what === "markdown") await bot.sendMarkdown(msg.chatId, rest, { responseAttribution: { instinctIds: [], warnedRules: [], runId: "run-h" } });
      if (what === "hang") await gate.wait("handler");
    });
  }
  if (input.feedback !== false) {
    bot.setFeedbackHandler({
      recordResponse: (chat: string, ref: string, a: any) => log(`record ${chat} ${ref} ${a.runId}`),
      react: (type: string, target: any, user: string, source: string) => {
        log(`react ${type} ${json(target)} ${user} ${source}`);
        return true;
      },
    });
  }
  const streams: string[] = [];
  let n = 0;
  for (const step of input.steps as any[]) {
    const [kind, a, b, c, e, f] = step.do;
    n++;
    switch (kind) {
      case "connect": watch(`connect${n}`, bot.connect()); break;
      case "disconnect": watch(`disconnect${n}`, bot.disconnect()); break;
      case "sendText": watch(`sendText${n}`, bot.sendText(a, b)); break;
      case "sendMarkdown":
        watch(`sendMarkdown${n}`, bot.sendMarkdown(a, b, c ? { responseAttribution: { instinctIds: [], warnedRules: [], runId: c } } : undefined));
        break;
      case "typing": watch(`typing${n}`, bot.sendTypingIndicator(a)); break;
      case "confirm":
        watch(`confirm${n}`, bot.requestConfirmation({
          chatId: a, question: b, options: c,
          ...(e === null || e === undefined ? {} : { details: e }),
          ...(f === null || f === undefined ? {} : { userId: f }),
        }));
        break;
      case "startStream":
        watch(`start${n}`, bot.startStreamingMessage(a).then((id: string | undefined) => (id === undefined ? id : (streams.push(id), id))));
        break;
      case "update": watch(`update${n}`, bot.updateStreamingMessage("c", streams[a] ?? "none", b)); break;
      case "finalize": watch(`finalize${n}`, bot.finalizeStreamingMessage("c", streams[a] ?? "none", b)); break;
      case "createThread": watch(`createThread${n}`, bot.createThread(a, b, c === null ? undefined : { autoArchiveDuration: c })); break;
      case "sendInThread": watch(`sendInThread${n}`, bot.sendInThread(a, b, c ? { markdown: true } : undefined)); break;
      case "advance": await advance(a); break;
      case "release": gate.release(a, b); break;
      case "health": log(`health ${bot.isHealthy()}`); break;
      case "claims": log(`claims ${a} ${bot.claimsChatId(a)}`); break;
      default: deliver(bot, n, step.do);
    }
    if (!step.now) await drain();
  }
  // Nothing of one scenario runs into the next. A plan may hold the disconnect for good.
  void bot.disconnect().catch(() => undefined);
  await drain();
  return events;
}

/** The pure functions, each case one call. */
function pure(op: string, input: any): unknown {
  if (op === "format") return formatters.formatToDiscordMarkdown(input.text);
  if (op === "truncate") return formatters.truncateForDiscord(input.text, input.max, input.ellipsis);
  if (op === "commands") return commands.getDefaultSlashCommands().map((c: any) => JSON.stringify(c.data.toJSON()));
  if (op === "reload") return JSON.stringify(commands.reloadCommand.data.toJSON());
  throw new Error(op);
}

/** The rate limiter on the scenario's clock. */
async function limiter(input: any): Promise<string[]> {
  reset();
  const limit = new DiscordRateLimiter(input.config);
  let n = 0;
  for (const step of input.steps as any[]) {
    const [kind, a] = step.do;
    if (kind === "acquire") {
      const id = ++n;
      void limit.acquire().then(() => log(`acquired ${id} ${since()}`));
    } else if (kind === "limit") limit.reportRateLimitError(a ?? undefined);
    else if (kind === "dispose") limit.dispose();
    else await advance(a);
    if (!step.now) await drain();
  }
  await advance(5000);
  return events;
}

const seed = process.env.SB_SEED;
for (const [name, opName, input] of seed === undefined ? scenarios() : heldout(Number(seed))) {
  if (opName === "scenario") await record.caseAsync(name, opName, input, () => scenario(input));
  else if (opName === "limiter") await record.caseAsync(name, opName, input, () => limiter(input));
  else record.case(name, opName, input, () => pure(opName, input));
}
record.write();

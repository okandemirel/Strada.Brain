// Records what the original bot.ts, on the installed discord.js, does with a fake gateway on
// loopback that goes quiet or asks for a new connection. It is W3-CH2/wire.mjs with a gateway that
// can be told to say no hello ("mute": the connections, counted from 0) or to answer no heartbeat
// ("noAck": likewise), and with every close code written as it came. record.mjs refuses to listen:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-channels/F1-DIFF/discord-gateway.mjs <name> \
//     > rust/fixtures/sb-channels/F1-DIFF/<name>.json
//
// plays <name>.steps.json. The waits are the library's own, so a mute connection takes a minute.
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire, registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const require = createRequire(here + "../../../../package.json");
const { WebSocketServer } = require("ws");
const logger = "data:text/javascript," + encodeURIComponent(
  "const n = (level) => (message, meta) => globalThis.__log(level, message, meta); const l = { info: n('info'), warn: n('warn'), error: n('error'), debug: n('debug') }; export const getLogger = () => l; export const getLoggerSafe = () => l;",
);
registerHooks({
  resolve(specifier, context, next) {
    let found;
    try {
      found = next(specifier, context);
    } catch (error) {
      if (!specifier.endsWith(".js")) throw error;
      found = next(specifier.slice(0, -3) + ".ts", context);
    }
    if (found.url.endsWith("/src/utils/logger.ts")) return { url: logger, shortCircuit: true };
    return found;
  },
});

const script = JSON.parse(readFileSync(here + process.argv[2] + ".steps.json", "utf8"));
const lines = [];
const log = (line) => lines.push(line);
globalThis.__log = (level, message, meta) => {
  if (script.logs) log(`log ${level} ${message}${meta === undefined ? "" : " " + JSON.stringify(meta, (_, v) => (v instanceof Error ? {} : v))}`);
};
/** What a script has some requests answered with: ["<method> <path>", status, body, times]. */
const answers = [];
/** What the gateway does with each identify, in turn: { close }, { silent } or { guilds, resumeAt }. */
const identifies = script.identify ?? [];
let port = 0;
let socket;
let sequence = 0;
let messageId = 7000;
let lastSent;
const failures = { 997: [429], 996: [500] };

const bot = { id: "1000", username: "brain", discriminator: "0", avatar: null, bot: true };
const user = (id, isBot) => ({ id, username: "u" + id, discriminator: "0", avatar: null, bot: !!isBot });
const member = (id, roles, isBot) => ({
  user: user(id, isBot), roles, joined_at: "2026-01-01T00:00:00+00:00", deaf: false, mute: false, flags: 0,
  permissions: "0",
});
const textChannel = (id) => ({ id, type: 0, guild_id: "900", name: "room" + id, position: 0, permission_overwrites: [] });
const channels = {
  100: textChannel("100"),
  101: { id: "101", type: 4, guild_id: "900", name: "cat", position: 0, permission_overwrites: [] },
  200: { id: "200", type: 1, recipients: [user("77")] },
  300: { ...textChannel("300"), guild_id: "910" },
  301: { ...textChannel("301"), guild_id: "920" },
  996: textChannel("996"),
  997: textChannel("997"),
  998: textChannel("998"),
};
const role = (id, name) => ({
  id, name, color: 0, hoist: false, position: 0, permissions: "0", managed: false, mentionable: false, flags: 0,
});
const guild = {
  id: "900", name: "g", icon: null, owner_id: "1", roles: [role("900", "@everyone"), role("901", "dev")],
  emojis: [], features: [], members: [member("1000", [], true)], member_count: 1, presences: [],
  channels: [channels[100], channels[101], channels[996], channels[997], channels[998]], threads: [],
  voice_states: [], stage_instances: [], guild_scheduled_events: [], stickers: [], large: false,
  unavailable: false, joined_at: "2026-01-01T00:00:00+00:00", afk_timeout: 300, verification_level: 0,
  default_message_notifications: 0, explicit_content_filter: 0, mfa_level: 0, nsfw_level: 0,
  premium_tier: 0, system_channel_flags: 0, preferred_locale: "en-US",
};
const message = (id, channel, content, extra = {}) => ({
  id, channel_id: channel, content, author: bot, timestamp: "2026-01-01T00:00:00+00:00",
  edited_timestamp: null, tts: false, mention_everyone: false, mentions: [], mention_roles: [],
  attachments: [], embeds: [], pinned: false, type: 0, ...extra,
});

/** Ids the fake made and the client's random ones, made the same on every run. */
const masked = (text) =>
  text.replace(/confirm_[0-9a-f]{12}/g, "confirm_<id>").replace(/"timestamp":"[^"]*"/g, '"timestamp":"<time>"').replace(/resets at \S+/, "resets at <time>")
    // The latency is that of a heartbeat sent at a random moment, if one has been by then.
    .replace(/("name":"Latency","value":")[^"]*/g, "$1<ms>");

function reply(response, status, body, headers = {}) {
  const text = body === undefined ? "" : JSON.stringify(body);
  response.writeHead(status, { ...(text ? { "content-type": "application/json" } : {}), ...headers });
  response.end(text);
}

function rest(request, response) {
  let body = "";
  request.on("data", (chunk) => (body += chunk));
  request.on("end", () => {
    const path = request.url.split("?")[0].replace("/api/v10", "");
    const query = request.url.includes("?") ? "?" + request.url.split("?")[1] : "";
    const open = request.headers.authorization === undefined ? " (no token)" : "";
    log(masked(`${request.method} ${path}${query}${open}${body ? " " + body : ""}`));
    const json = body ? JSON.parse(body) : {};
    const given = answers.find((a) => a[0] === `${request.method} ${path}` && a[3] !== 0);
    if (given) {
      given[3]--;
      if (typeof given[2] !== "string") return reply(response, given[1], given[2] ?? undefined);
      response.writeHead(given[1], { "content-type": "text/html" });
      return response.end(given[2]);
    }
    if (path === "/gateway/bot") {
      return reply(response, 200, {
        url: `ws://127.0.0.1:${port}`, shards: 1,
        session_start_limit: { total: 1000, remaining: script.remaining ?? 999, reset_after: 0, max_concurrency: 1 },
      });
    }
    if (request.method === "PUT") return reply(response, 200, []);
    let match;
    if ((match = /^\/channels\/(\d+)$/.exec(path))) {
      const channel = channels[match[1]];
      return channel ? reply(response, 200, channel) : reply(response, 404, { message: "Unknown Channel", code: 10003 });
    }
    if ((match = /^\/channels\/(\d+)\/messages(\/\d+)?$/.exec(path))) {
      const [, channel, one] = match;
      if (channel === "998") return reply(response, 403, { message: "Missing Access", code: 50001 });
      const failure = failures[channel]?.shift();
      if (failure === 429) {
        return reply(response, 429, { message: "You are being rate limited.", retry_after: 0.2, global: false }, {
          "retry-after": "1", "x-ratelimit-limit": "5", "x-ratelimit-remaining": "0",
          "x-ratelimit-reset": String(Date.now() / 1000 + 0.2), "x-ratelimit-reset-after": "0.2",
          "x-ratelimit-bucket": "b" + channel, "x-ratelimit-scope": "user",
        });
      }
      if (failure === 500) return reply(response, 500, { message: "Internal Server Error", code: 0 });
      if (request.method === "GET") return reply(response, 200, message(one.slice(1), channel, "old"));
      const id = one ? one.slice(1) : String(++messageId);
      if (json.components?.length) lastSent = { id, channel, components: json.components };
      return reply(response, 200, message(id, channel, json.content ?? "", {
        embeds: json.embeds ?? [], components: json.components ?? [],
      }));
    }
    if (/\/typing$/.test(path)) return reply(response, 204);
    if ((match = /^\/channels\/(\d+)\/threads$/.exec(path))) {
      return reply(response, 201, {
        id: "6000", type: 11, guild_id: "900", parent_id: match[1], name: json.name, owner_id: "1000",
        thread_metadata: { archived: false, auto_archive_duration: 60, archive_timestamp: "2026-01-01T00:00:00+00:00", locked: false },
      });
    }
    if (/^\/interactions\//.test(path)) return reply(response, 204);
    if (/^\/webhooks\//.test(path)) return reply(response, 200, message("8000", "100", json.content ?? ""));
    if (/^\/guilds\/900\/members\/\d+$/.test(path)) return reply(response, 200, member(path.split("/").pop(), ["901"]));
    return reply(response, 404, { message: "404: Not Found", code: 0 });
  });
}

const send = (payload) => socket.send(JSON.stringify(payload));
const dispatch = (t, d) => send({ op: 0, s: ++sequence, t, d });

let connections = 0;
function gateway(connection) {
  socket = connection;
  const at = connections++;
  if (script.mute?.includes(at)) log("no hello");
  else send({ op: 10, d: { heartbeat_interval: script.heartbeat ?? 45000 } });
  connection.on("message", (raw) => {
    const payload = JSON.parse(String(raw));
    if (payload.op === 1 && !script.noAck?.includes(at)) send({ op: 11, d: null });
    if (payload.op === 2) {
      log(`identify ${payload.d.intents}`);
      const { close, silent, guilds, resumeAt } = identifies.shift() ?? {};
      if (close) return connection.close(close);
      if (silent) return;
      dispatch("READY", {
        v: 10, user: bot, guilds: (guilds ?? ["900"]).map((id) => ({ id, unavailable: true })), session_id: "session",
        resume_gateway_url: resumeAt ?? `ws://127.0.0.1:${port}`, application: { id: "1000", flags: 0 },
      });
      // By itself, so that it comes in a read of its own; or in the same read as READY.
      if (script.together) dispatch("GUILD_CREATE", guild);
      else setTimeout(() => dispatch("GUILD_CREATE", guild), 100);
    }
    if (payload.op === 6) {
      log(`resume ${payload.d.session_id}`);
      dispatch("RESUMED", {});
    }
  });
  connection.on("close", (code) => {
    if (code !== 1006) log(`closed ${code}`);
  });
}

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
/** Until nothing has been written for a while. */
async function quiet() {
  let seen = -1;
  for (let i = 0; i < 100 && seen !== lines.length; i++) {
    seen = lines.length;
    await wait(400);
  }
}

const server = createServer(rest);
/** The first upgrades a script has refused, by their status; 0 gets no answer. */
const refused = script.refuse ?? [];
const admit = (_, take) => (refused[0] === 0 ? refused.shift() : take(refused.length === 0, refused.shift(), ""));
new WebSocketServer({ server, verifyClient: admit }).on("connection", gateway);
await new Promise((done) => server.listen(0, "127.0.0.1", done));
port = server.address().port;
require("@discordjs/rest").DefaultRestOptions.api = `http://127.0.0.1:${port}/api`;

const src = here + "../../../../src/";
const { DiscordChannel } = await import(src + "channels/discord/bot.ts");
const { getDefaultSlashCommands } = await import(src + "channels/discord/commands.ts");
const { AuthManager } = await import(src + "security/auth.ts");

const auth = new AuthManager([], { allowedDiscordIds: new Set(["77"]), allowedDiscordRoles: new Set(["901"]) });
const channel = new DiscordChannel("tok", auth, { guildId: script.guildId, slashCommands: getDefaultSlashCommands() });
channel.onMessage(async (m) => {
  log(`incoming ${m.chatId} ${m.userId} ${JSON.stringify(m.text)} ${m.replyTo ?? ""}`);
});
channel.setFeedbackHandler({
  recordResponse: (chat, ref, a) => log(`record ${chat} ${ref} ${a.runId}`),
  react: (type, target, userId, source) => (log(`react ${type} ${JSON.stringify(target)} ${userId} ${source}`), true),
});
const done = (name, promise) =>
  promise.then(
    (value) => log(`${name} ok ${value === undefined ? "" : JSON.stringify(value)}`.trim()),
    (error) => log(masked(`${name} failed ${error.message}`)),
  );

let interaction = 3000;
const interact = (extra) =>
  dispatch("INTERACTION_CREATE", {
    id: String(++interaction), application_id: "1000", token: "itok", version: 1, channel_id: "100",
    guild_id: "900", channel: textChannel("100"), member: member("77", ["901"]), locale: "en-US",
    entitlements: [], app_permissions: "0", authorizing_integration_owners: {}, attachment_size_limit: 1,
    ...extra,
  });

for (const [kind, ...args] of script.steps) {
  log(`> ${kind} ${typeof args[0] === "string" ? args[0] : ""}`.trim());
  if (kind === "connect") await done("connect", channel.connect());
  else if (kind === "connecting") void done("connect", channel.connect());
  else if (kind === "disconnecting") void done("disconnect", channel.disconnect());
  else if (kind === "disconnect") await done("disconnect", channel.disconnect());
  else if (kind === "sendText") await done(kind, channel.sendText(args[0], args[1]));
  else if (kind === "sendMarkdown") await done(kind, channel.sendMarkdown(args[0], args[1], { responseAttribution: { instinctIds: [], warnedRules: [], runId: "run1" } }));
  else if (kind === "typing") await done(kind, channel.sendTypingIndicator(args[0]));
  else if (kind === "createThread") await done(kind, channel.createThread(args[0], args[1]));
  else if (kind === "stream") {
    const [chat, first, second, last] = args;
    const id = await channel.startStreamingMessage(chat);
    await channel.updateStreamingMessage(chat, id, first);
    await wait(1200);
    await channel.updateStreamingMessage(chat, id, second);
    await wait(1200);
    await done(kind, channel.finalizeStreamingMessage(chat, id, last));
  } else if (kind === "message") {
    const m = args[0];
    dispatch("MESSAGE_CREATE", message(m.id, m.channel_id, m.content, {
      author: user(m.author, m.bot),
      ...(m.guild_id ? { guild_id: m.guild_id, member: { ...member(m.author, m.roles), user: undefined } } : {}),
    }));
  } else if (kind === "confirm") {
    void done(kind, channel.requestConfirmation({ chatId: args[0], question: args[1], options: args[2], userId: "77" }));
  } else if (kind === "click") {
    const button = lastSent.components[0].components[args[2]];
    interact({
      type: 3, data: { custom_id: button.custom_id, component_type: 2 },
      member: member(args[1], ["901"]),
      message: message(lastSent.id, args[0], "", { components: lastSent.components }),
    });
  } else if (kind === "command") {
    interact({ type: 2, data: { id: "4", name: args[0], type: 1, options: args[1] } });
  } else if (kind === "react") {
    const [id, emoji, who] = args;
    dispatch("MESSAGE_REACTION_ADD", {
      user_id: who, channel_id: "100", message_id: id, guild_id: "900", member: member(who, ["901"]),
      emoji: { id: null, name: emoji }, burst: false, type: 0,
    });
  } else if (kind === "dispatch") dispatch(args[0], args[1]);
  else if (kind === "frame") send(args[0]);
  else if (kind === "answer") answers.push([...args]);
  else if (kind === "health") log(`health ${channel.isHealthy()}`);
  else if (kind === "wait") await wait(args[0]);
  else if (kind === "drop") {
    socket.terminate();
    await wait(6000);
  } else if (kind === "dropping") {
    socket.terminate();
    await wait(30);
  } else if (kind === "reset") {
    socket._socket.resetAndDestroy();
    await wait(6000);
  } else if (kind === "broken") {
    // A frame with all reserved bits set, which no client takes.
    socket._socket.write(Buffer.from([0xff, 0x00]));
    await wait(6000);
  } else if (kind === "close") {
    socket.close(args[0]);
    await wait(6000);
  } else if (kind === "resume") {
    socket.close(4000);
    await wait(6000);
  }
  // The next step comes while the client waits to connect again.
  if (kind !== "dropping") await quiet();
}
console.log(JSON.stringify(lines, null, 1));
process.exit(0);

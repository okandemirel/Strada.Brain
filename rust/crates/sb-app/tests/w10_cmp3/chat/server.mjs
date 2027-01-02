// The fake chat services of the W10-CMP3 comparison: one loopback server that plays Telegram,
// Slack and Discord, keeps what it is sent, and does what the test tells it at `/_do`. Both
// daemons talk to it over plain HTTP and WebSocket. It prints its port and runs until killed.
import { createServer } from "node:http";
import { WebSocketServer } from "ws";

/** What the daemon sent, in order, as `{service, method, path, body}`. */
const log = [];
/** Telegram updates not yet taken, and the poll that waits for them. */
const updates = [];
let poll;
let updateId = 100;
let messageId = 7000;
/** The sockets a service holds open: Slack's and Discord's. */
const sockets = { slack: new Set(), discord: new Set() };
/** Files the daemon may fetch: path to content. */
const files = new Map();
let port = 0;

const reply = (response, status, body, type = "application/json") => {
  const text = typeof body === "string" || Buffer.isBuffer(body) ? body : JSON.stringify(body);
  response.writeHead(status, { "content-type": type, "content-length": Buffer.byteLength(text) });
  response.end(text);
};

/** A multipart body as its parts' names and text, without the random boundary. */
function parts(type, body) {
  const boundary = /boundary=("?)([^";]+)\1/.exec(type)?.[2];
  if (!boundary) return body.toString("utf8");
  return body
    .toString("latin1")
    .split(`--${boundary}`)
    .slice(1, -1)
    .map((part) => {
      const at = part.indexOf("\r\n\r\n");
      const head = part.slice(0, at).replace(/\r\n/g, " ").trim();
      return { head, body: Buffer.from(part.slice(at + 4, -2), "latin1").toString("utf8") };
    });
}

function parsed(type = "", body) {
  if (!body.length) return null;
  const text = body.toString("utf8");
  if (type.includes("json")) {
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  }
  if (type.includes("x-www-form-urlencoded")) return Object.fromEntries(new URLSearchParams(text));
  if (type.includes("multipart")) return parts(type, body);
  return text;
}

function telegram(response, method, body) {
  const ok = (result) => reply(response, 200, { ok: true, result });
  if (method === "getUpdates") {
    const offset = Number(body?.offset ?? 0);
    while (updates.length && updates[0].update_id < offset) updates.shift();
    if (updates.length) return ok(updates.slice());
    poll?.end();
    const wait = setTimeout(() => poll?.answer([]), 20_000);
    poll = {
      answer: (result) => {
        clearTimeout(wait);
        poll = undefined;
        ok(result);
      },
      end: () => {
        clearTimeout(wait);
        poll = undefined;
        response.destroy();
      },
    };
    return;
  }
  if (method === "getMe") {
    return ok({ id: 42, is_bot: true, first_name: "Brain", username: "brain_bot", can_join_groups: true, can_read_all_group_messages: false, supports_inline_queries: false });
  }
  if (method === "getFile") return ok({ file_id: body.file_id, file_unique_id: "u1", file_size: files.get(`/file/doc/${body.file_id}`)?.length ?? 0, file_path: `doc/${body.file_id}` });
  if (method === "sendMessage" || method === "editMessageText" || method === "sendDocument" || method === "sendPhoto") {
    return ok({ message_id: body?.message_id ?? ++messageId, date: 1767225600, chat: { id: Number(body?.chat_id ?? 111), type: "private" }, text: typeof body?.text === "string" ? body.text : "" });
  }
  return ok(true);
}

const bot = { id: "1000", username: "brain", discriminator: "0", avatar: null, bot: true };
const textChannel = { id: "100", type: 0, guild_id: "900", name: "room", position: 0, permission_overwrites: [] };
const role = { id: "900", name: "@everyone", color: 0, hoist: false, position: 0, permissions: "0", managed: false, mentionable: false, flags: 0 };
const joined = "2026-01-01T00:00:00+00:00";
const guild = {
  id: "900", name: "g", icon: null, owner_id: "1", roles: [role], emojis: [], features: [],
  members: [{ user: bot, roles: [], joined_at: joined, deaf: false, mute: false, flags: 0 }], member_count: 1,
  presences: [], channels: [textChannel], threads: [], voice_states: [], stage_instances: [],
  guild_scheduled_events: [], stickers: [], large: false, unavailable: false, joined_at: joined,
  afk_timeout: 300, verification_level: 0, default_message_notifications: 0, explicit_content_filter: 0,
  mfa_level: 0, nsfw_level: 0, premium_tier: 0, system_channel_flags: 0, preferred_locale: "en-US",
};
let sequence = 0;

function discordMessage(id, content) {
  return {
    id, channel_id: "100", content, author: bot, timestamp: joined, edited_timestamp: null, tts: false,
    mention_everyone: false, mentions: [], mention_roles: [], attachments: [], embeds: [], pinned: false, type: 0,
  };
}

function discord(response, method, path, body) {
  if (path === "/gateway/bot") {
    return reply(response, 200, {
      url: `ws://127.0.0.1:${port}/gateway`, shards: 1,
      session_start_limit: { total: 1000, remaining: 999, reset_after: 0, max_concurrency: 1 },
    });
  }
  if (method === "PUT") return reply(response, 200, []);
  if (path === "/users/@me") return reply(response, 200, bot);
  if (path === "/channels/100") return reply(response, 200, textChannel);
  if (path.endsWith("/typing") || path.startsWith("/interactions/")) {
    response.writeHead(204);
    return response.end();
  }
  if (path.startsWith("/channels/100/messages")) {
    const id = method === "POST" ? String(++messageId) : path.split("/").at(-1);
    return reply(response, 200, discordMessage(id, body?.content ?? ""));
  }
  reply(response, 404, { message: "Unknown", code: 0 });
}

function dispatch(socket, t, d) {
  socket.send(JSON.stringify({ op: 0, t, s: ++sequence, d }));
}

function gateway(socket, path) {
  sockets.discord.add(socket);
  socket.on("close", () => sockets.discord.delete(socket));
  socket.on("error", () => {});
  socket.send(JSON.stringify({ op: 10, d: { heartbeat_interval: 45_000 } }));
  socket.on("message", (raw) => {
    const { op, d } = JSON.parse(raw.toString("utf8"));
    if (op === 1) return socket.send(JSON.stringify({ op: 11 }));
    const name = { 2: "identify", 6: "resume" }[op] ?? `op ${op}`;
    log.push({ service: "discord", method: name, path: path.split("?")[0], body: { ...d, token: undefined } });
    if (op === 2) {
      // Both in one write: whether the client reads them together is not left to chance, and
      // with it the order in which it logs that it is ready and registers its commands.
      socket._socket.cork();
      dispatch(socket, "READY", {
        v: 10, user: bot, guilds: [{ id: "900", unavailable: true }], session_id: "session1",
        resume_gateway_url: `ws://127.0.0.1:${port}/resume`, application: { id: "1000", flags: 0 },
      });
      dispatch(socket, "GUILD_CREATE", guild);
      socket._socket.uncork();
    } else if (op === 6) {
      dispatch(socket, "RESUMED", {});
    }
  });
}

let slackTs = 0;
/** The Socket Mode address the next connection is told, when the test names one. */
let socketUrl;

function slack(response, method, body) {
  const ok = (more) => reply(response, 200, { ok: true, ...more });
  if (method === "auth.test") return ok({ url: "https://invented.slack.com/", team: "invented", user: "brain", team_id: "T1", user_id: "U000BOT", bot_id: "B000" });
  if (method === "apps.connections.open") return ok({ url: socketUrl ?? `ws://127.0.0.1:${port}/slack` });
  if (method === "chat.postMessage" || method === "chat.update" || method === "chat.postEphemeral") {
    const ts = body?.ts ?? `1767225600.${String(++slackTs).padStart(6, "0")}`;
    return ok({ channel: body?.channel ?? "C100", ts, message: { ts, text: body?.text ?? "" } });
  }
  return ok({});
}

function socketMode(socket) {
  sockets.slack.add(socket);
  socket.on("close", () => sockets.slack.delete(socket));
  socket.on("error", () => {});
  socket.send(JSON.stringify({ type: "hello", num_connections: 1, connection_info: { app_id: "A1" }, debug_info: { host: "invented", approximate_connection_time: 3600 } }));
  socket.on("message", (raw) => log.push({ service: "slack", method: "ack", body: JSON.parse(raw.toString("utf8")) }));
}

const server = createServer((request, response) => {
  const chunks = [];
  request.on("data", (c) => chunks.push(c));
  request.on("end", () => {
    const raw = Buffer.concat(chunks);
    const path = request.url;
    if (path === "/_log") return reply(response, 200, log);
    if (path === "/_do") return reply(response, 200, act(JSON.parse(raw.toString("utf8"))));
    const body = parsed(request.headers["content-type"], raw);
    const bot = /^\/bot[^/]+\/(\w+)/.exec(path);
    const file = /^\/file\/bot[^/]+(\/.*)$/.exec(path);
    if (bot) {
      log.push({ service: "telegram", method: bot[1], body });
      return telegram(response, bot[1], body);
    }
    if (file) {
      log.push({ service: "telegram", method: "download", path: file[1] });
      const content = files.get(`/file${file[1]}`);
      return content === undefined ? reply(response, 404, "no such file", "text/plain") : reply(response, 200, content, "text/plain");
    }
    const api = /^\/api\/v10(\/[^?]*)/.exec(path);
    if (api) {
      log.push({ service: "discord", method: request.method, path: api[1], body });
      return discord(response, request.method, api[1], body);
    }
    const web = /^\/api\/([^?]+)/.exec(path);
    if (web) {
      log.push({ service: "slack", method: web[1], body });
      return slack(response, web[1], body);
    }
    if (files.has(path)) {
      log.push({ service: "files", method: request.method, path });
      return reply(response, 200, files.get(path), "text/plain");
    }
    log.push({ service: "unknown", method: request.method, path });
    reply(response, 404, { ok: false });
  });
});

new WebSocketServer({ server }).on("connection", (socket, request) =>
  request.url.startsWith("/slack") ? socketMode(socket) : gateway(socket, request.url),
);

function act(order) {
  if (order.do === "reset") {
    log.length = 0;
    updates.length = 0;
    files.clear();
    updateId = 100;
    messageId = 7000;
    sequence = 0;
    slackTs = 0;
    socketUrl = order.socket;
  } else if (order.do === "file") {
    files.set(order.path, Buffer.from(order.content, "utf8"));
  } else if (order.do === "update") {
    updates.push({ update_id: ++updateId, ...order.update });
    poll?.answer(updates.slice());
  } else if (order.do === "slack") {
    for (const socket of sockets.slack) socket.send(JSON.stringify(order.envelope));
  } else if (order.do === "dispatch") {
    for (const socket of sockets.discord) dispatch(socket, order.t, order.d);
  } else if (order.do === "drop") {
    // The poll that waits ends without an answer, and every socket is cut.
    let dropped = 0;
    if (poll) dropped++;
    poll?.end();
    for (const socket of [...sockets.slack, ...sockets.discord]) {
      socket.terminate();
      dropped++;
    }
    return { dropped };
  }
  return {};
}

server.listen(0, "127.0.0.1", () => {
  port = server.address().port;
  process.stdout.write(`${port}\n`);
});

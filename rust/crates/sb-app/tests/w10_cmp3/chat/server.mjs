// The fake chat services of the W10-CMP3 comparison: one loopback server that plays Telegram,
// Slack and Discord, keeps what it is sent, and does what the test tells it at `/_do`. Both
// daemons talk to it over plain HTTP and WebSocket. It prints its port and runs until killed.
import { createServer } from "node:http";
import { createRequire } from "node:module";

const require = createRequire(new URL("../../../../../../package.json", import.meta.url));
const { WebSocketServer } = require("ws");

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
    log.push({ service: "unknown", method: request.method, path });
    reply(response, 404, { ok: false });
  });
});

function act(order) {
  if (order.do === "reset") {
    log.length = 0;
    updates.length = 0;
    files.clear();
    updateId = 100;
    messageId = 7000;
  } else if (order.do === "file") {
    files.set(order.path, Buffer.from(order.content, "utf8"));
  } else if (order.do === "update") {
    updates.push({ update_id: ++updateId, ...order.update });
    poll?.answer(updates.slice());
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

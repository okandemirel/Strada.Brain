// Records what the installed @discordjs/rest makes of answers and of connections that end, against a
// fake server on loopback that this script plays. `record.mjs` cannot run this (its sandbox refuses
// to listen), so it runs by itself and lets connections to loopback through only:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-channels/F1-DIFF/discord-rest.ts \
//     > rust/fixtures/sb-channels/F1-DIFF/discord-rest.json
import net from "node:net";
import { createRequire } from "node:module";

const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const to = typeof first === "object" ? first : { port: first, host: args[1] };
  if (to.host !== "127.0.0.1") throw new Error(`no network: ${to.host}`);
  return (connect as any).apply(this, args);
} as never;

const require = createRequire(import.meta.url);
const { REST } = createRequire(require.resolve("discord.js"))("@discordjs/rest");

/** What the server does with a request: an answer, or the end of the connection. */
type Act =
  | {
      status: number; type?: string; body?: string; headers?: Record<string, string>; keep?: boolean;
      /** The body stays short of its length, and the connection ends so. */
      cut?: "reset" | "close";
      /** How long the body comes after the head, in milliseconds. */
      late?: number;
      /** No length is told: the body goes on to the end of the connection. */
      open?: boolean;
    }
  | "reset"
  | "close";
/** A request the case makes. */
type Ask = { method: string; path: string; open?: boolean; body?: unknown };
/** With `values`, what is told holds the `id` of the answer. */
type Case = { name: string; acts: Act[]; asks: Ask[]; together?: boolean; values?: boolean };

const ok: Act = { status: 200, type: "application/json", body: '{"id":"1"}' };
const get: Ask = { method: "GET", path: "/channels/100000000000000001" };
const post: Ask = { method: "POST", path: "/channels/100000000000000001/messages", body: { content: "a" } };
const one = (name: string, ...acts: Act[]): Case => ({ name, acts, asks: [get] });
const value = (name: string, ...acts: Act[]): Case => ({ name, values: true, acts, asks: [get] });
const edit = (n: number): Ask => ({
  method: "PATCH", path: `/channels/100000000000000001/messages/20000000000000000${n}`, body: { content: "a" },
});
const typing: Ask = { method: "POST", path: "/channels/100000000000000001/typing" };
const html = "<html><body>no</body></html>";
const json = "application/json";

/** An answer that tells of its bucket, which is reset in a second. */
function bucket(status: number, remaining: number, name = "b"): Act {
  const headers = {
    "x-ratelimit-limit": "5", "x-ratelimit-remaining": String(remaining), "x-ratelimit-reset-after": "1",
    "x-ratelimit-bucket": name, "x-ratelimit-scope": "user",
  };
  return { status, type: "application/json", body: '{"id":"1"}', headers };
}

/** A 429 whose bucket is reset in 0.2 s. */
function limit(retryAfter: number, remaining: number): Act {
  const headers = {
    "retry-after": String(retryAfter), "x-ratelimit-limit": "5", "x-ratelimit-remaining": String(remaining),
    "x-ratelimit-reset-after": "0.2", "x-ratelimit-bucket": "b", "x-ratelimit-scope": "user",
  };
  return { status: 429, type: json, body: '{"message":"wait","retry_after":0.1,"global":false}', headers };
}

const cases: Case[] = [
  one("reset once", "reset", ok),
  one("reset three times", "reset", "reset", "reset", ok),
  { name: "reset on a connection that was kept", acts: [{ ...(ok as object), keep: true } as Act, "reset", ok], asks: [get, get] },
  one("reset four times", "reset", "reset", "reset", "reset", ok),
  one("closed without an answer", "close", ok),
  one("a page for 404", { status: 404, type: "text/html", body: html }, ok),
  one("a page for 400", { status: 400, type: "text/html; charset=utf-8", body: html }, ok),
  one("nothing for 403", { status: 403 }, ok),
  one("json for 404 told as text", { status: 404, type: "text/plain", body: '{"code":10003,"message":"m"}' }, ok),
  one("json for 404", { status: 404, type: "application/json; charset=utf-8", body: '{"code":10003,"message":"m"}' }, ok),
  one("a broken body told as json", { status: 400, type: json, body: html }, ok),
  one("nothing told as json", { status: 400, type: json, body: "" }, ok),
  one("a string for 400", { status: 400, type: json, body: '"text"' }, ok),
  one("a number for 400", { status: 400, type: json, body: "5" }, ok),
  one("true for 400", { status: 400, type: json, body: "true" }, ok),
  one("null for 400", { status: 400, type: json, body: "null" }, ok),
  one("a list for 400", { status: 400, type: json, body: "[1]" }, ok),
  { name: "a page for 401", acts: [{ status: 401, type: "text/html", body: html }, ok], asks: [get, get] },
  one("a page for 502", ...Array(4).fill({ status: 502, type: "text/html", body: html })),
  one("a page for 503", ...Array(4).fill({ status: 503, type: "text/html", body: html })),
  one("a page for 520", ...Array(4).fill({ status: 520, type: "text/html", body: html })),
  one("nothing for 505", ...Array(4).fill({ status: 505 })),
  one("a page for 500 and then an answer", { status: 500, type: "text/html", body: html }, ok),
  {
    name: "interaction callbacks side by side",
    together: true,
    acts: [{ status: 204 }, { status: 204 }, { status: 204 }],
    asks: [1, 2, 3].map((n) => ({
      method: "POST", path: `/interactions/30000000000000000${n}/tok${n}/callback`, open: true, body: { type: 5 },
    })),
  },
  {
    name: "messages of one channel one after another",
    together: true,
    acts: [ok, ok, ok],
    asks: [post, post, post],
  },
  {
    name: "a message told to wait with its bucket spent",
    acts: [limit(3, 0), ok],
    asks: [post],
  },
  {
    name: "a message told to wait with turns left",
    acts: [limit(1, 4), ok],
    asks: [post],
  },
  {
    name: "a callback told to wait",
    acts: [
      { status: 429, type: json, body: '{"message":"wait","retry_after":0.1,"global":false}', headers: { "retry-after": "1" } },
      { status: 204 },
    ],
    asks: [{ method: "POST", path: "/interactions/300000000000000001/tok/callback", open: true, body: { type: 5 } }],
  },
  value("an answer", ok),
  value("json told as text", { status: 200, type: "text/plain", body: '{"id":"1"}' }),
  value("json told as nothing", { status: 200, body: '{"id":"1"}' }),
  value("a page told as json", { status: 200, type: json, body: html }),
  value("an empty answer told as json", { status: 200, type: json, body: "" }),
  value("json for 302", { status: 302, type: json, body: '{"id":"1"}', headers: { location: "/elsewhere" } }),
  value("an answer reset in its body", { status: 200, type: json, body: '{"id"', cut: "reset" }, ok),
  value("an answer closed in its body", { status: 200, type: json, body: '{"id"', cut: "close" }, ok),
  value("an answer without a length that ends in a reset", { status: 200, type: json, body: '{"id":"1"}', cut: "reset", open: true }, ok),
  value("a kept answer reset in its body", { status: 200, type: json, body: '{"id"', cut: "reset", keep: true }, ok),
  value("a kept answer closed in its body", { status: 200, type: json, body: '{"id"', cut: "close", keep: true }, ok),
  value("an error reset in its body", { status: 404, type: json, body: '{"id"', cut: "reset" }, ok),
  value("a body that takes its time", { status: 200, type: json, body: '{"id":"1"}', late: 16_000 }, ok),
  { name: "an edit asked again keeps its place", together: true, acts: [{ status: 500 }, ok, ok], asks: [edit(1), edit(2)] },
  { name: "an edit reset keeps its place", together: true, acts: ["reset", ok, ok], asks: [edit(1), edit(2)] },
  { name: "typing beside a message", together: true, acts: [ok, ok, ok], asks: [typing, post, get] },
  { name: "an edit told to wait and another", acts: [limit(1, 4), ok, ok], asks: [edit(1), edit(2)], together: true },
  { name: "an edit told to wait and two others", acts: [limit(1, 0), ok, ok, ok], asks: [edit(1), edit(2), edit(3)], together: true },
  { name: "two edits told to wait", acts: [limit(1, 4), limit(1, 4), ok, ok, ok], asks: [edit(1), edit(2), edit(3)], together: true },
  { name: "a bucket spent at the first answer", acts: [bucket(200, 0), bucket(200, 0), bucket(200, 0)], asks: [edit(1), edit(2), edit(3)] },
  { name: "a bucket spent with edits waiting", acts: [bucket(200, 0), bucket(200, 0), bucket(200, 0)], asks: [edit(1), edit(2), edit(3)], together: true },
  { name: "a bucket two routes share", acts: [bucket(200, 1), bucket(200, 1), bucket(200, 0), ok], asks: [edit(1), post, edit(2), post] },
  {
    name: "a 429 for all routes",
    acts: [
      { status: 429, type: json, body: "{}", headers: { "retry-after": "1", "x-ratelimit-global": "true", "x-ratelimit-scope": "global" } },
      ok, ok,
    ],
    asks: [edit(1), typing],
  },
  { name: "a 429 that names no time", acts: [{ status: 429, type: json, body: "{}" }, ok], asks: [edit(1)] },
  { name: "many messages of one second", acts: [], asks: Array.from({ length: 52 }, () => ({ ...get })) },
  {
    name: "errors in the body",
    acts: [
      { status: 400, type: json, body: '{"code":50035,"message":"Invalid","errors":{"a":{"0":{"b":{"_errors":[{"code":"X","message":"no"}]}}},"_errors":[{"code":"Y","message":"top"}]}}' },
      { status: 400, type: json, body: '{"error":"invalid_x","error_description":"why"}' },
      { status: 400, type: json, body: '{"code":null}' },
      { status: 400, type: json, body: '{"code":0,"message":"","errors":{"a":"text"}}' },
    ],
    asks: [get, get, get, get],
  },
];

async function play(c: Case) {
  const lines: string[] = [];
  let next = 0;
  /** The answers of a case whose requests come together, held until no more arrive. */
  const held: (() => void)[] = [];
  let timer: NodeJS.Timeout | undefined;
  const release = () => {
    for (const give of held.splice(0)) give();
  };
  const sockets = new Set<net.Socket>();
  const server = net.createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => {});
    let read = Buffer.alloc(0);
    socket.on("data", (chunk) => {
      read = Buffer.concat([read, chunk]);
      for (;;) {
        const end = read.indexOf("\r\n\r\n");
        if (end < 0) return;
        const head = read.subarray(0, end).toString();
        const length = Number(/\ncontent-length: (\d+)/i.exec(head)?.[1] ?? 0);
        if (read.length < end + 4 + length) return;
        read = read.subarray(end + 4 + length);
        const at = next++;
        lines.push(head.split("\r\n")[0].replace(" HTTP/1.1", ""));
        const act = c.acts[at] ?? ok;
        const give = () => {
          if (act === "reset") return void socket.resetAndDestroy();
          if (act === "close") return void socket.end();
          const body = act.body ?? "";
          const fields = [
            `HTTP/1.1 ${act.status} X`,
            ...(act.type ? [`content-type: ${act.type}`] : []),
            ...(act.status === 204 || act.open ? [] : [`content-length: ${Buffer.byteLength(body) + (act.cut ? 9 : 0)}`]),
            ...Object.entries(act.headers ?? {}).map(([k, v]) => `${k}: ${v}`),
            ...(act.keep ? [] : ["connection: close"]),
          ];
          lines.push(`answered ${at + 1}`);
          const head = `${fields.join("\r\n")}\r\n\r\n`;
          if (act.cut) {
            socket.write(head + body);
            // The head is read before the end comes.
            return void setTimeout(() => (act.cut === "reset" ? socket.resetAndDestroy() : socket.end()), 100);
          }
          if (act.late) {
            socket.write(head);
            return void setTimeout(() => socket.end(body), act.late);
          }
          socket.write(head + body);
          if (!act.keep) socket.end();
        };
        if (!c.together) return give();
        held.push(give);
        clearTimeout(timer);
        timer = setTimeout(release, 300);
      }
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address() as net.AddressInfo;
  const rest = new REST({ api: `http://127.0.0.1:${port}/api` }).setToken("tok");
  const ask = (a: Ask) =>
    rest[a.method.toLowerCase()](a.path, { body: a.body, auth: !a.open }).then(
      (v: any) => (c.values ? `ok ${v?.id}` : "ok"),
      (e: any) => `err ${e.name}: ${e.message}${e.status === undefined ? "" : ` (${e.status})`}`,
    );
  const results: string[] = [];
  const began = Date.now();
  if (c.together) results.push(...(await Promise.all(c.asks.map(ask))));
  else for (const a of c.asks) results.push(await ask(a));
  clearTimeout(timer);
  for (const socket of sockets) socket.destroy();
  server.close();
  // Whole seconds only: what a `Retry-After` is waited for.
  const atLeastMs = Math.floor((Date.now() - began) / 1000) * 1000;
  return { ...c, lines, results, atLeastMs };
}

const played = [];
for (const c of cases) played.push(await play(c));
process.stdout.write(JSON.stringify(played, null, 1) + "\n");
process.exit(0);

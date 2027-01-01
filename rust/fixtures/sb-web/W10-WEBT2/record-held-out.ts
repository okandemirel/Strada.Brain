// Records the original canvas and change review handlers behind a real `http` server, on inputs
// their own tests do not reach: odd URLs and escapes, odd JSON types in a body, rows with odd
// column values, corrupt columns, and decision bodies.
//
//   node rust/crates/sb-replay/node/record.mjs \
//     rust/fixtures/sb-web/W10-WEBT2/record-held-out.ts rust/fixtures/sb-web/W10-WEBT2/held-out.json
//
// Nothing listens: each request goes over a pair of in-memory streams the server takes for a
// connection. A step without an answer waits until its body was read, or its connection closed.
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { duplexPair } from "node:stream";
import Database from "better-sqlite3";
import { canvasCases, canvasTables, reviewCases } from "./held-out-cases.ts";

const NOW = Date.parse("2026-03-04T05:06:07.000Z");
Date.now = () => NOW;
const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-webt2-")));
const { createLogger, getLogRingBuffer } = await load("utils/logger");
const logger = createLogger("warn", join(root, "record.log"));
// Only the ring buffer stays: a transport that waits for a file would hold the others up.
for (const transport of [...logger.transports]) {
  if (["Console", "File"].includes(transport.constructor.name)) logger.remove(transport);
}
const { handleCanvasRoute } = await load("dashboard/canvas-routes");
const { CanvasStorage } = await load("dashboard/canvas-storage");
const { handleChangeReviewRoute } = await load("dashboard/change-review-routes");
const { DashboardServer } = await load("dashboard/server");
const { setInstanceIdentityStore } = await load("channels/web/instance-authorization");

type Json = any;
const store = (ids: string[]) => ({
  verify: (id: string, token: string) => ids.includes(id) && token === `t-${id}`,
  ownerProfileId: () => ids[0],
  has: (id: string) => ids.includes(id),
  count: () => ids.length,
});
const broken = () => { throw new Error("identity database is locked"); };
const identify = (ids: string[] | "broken") =>
  setInstanceIdentityStore(ids === "broken" ? { verify: broken, ownerProfileId: broken, has: broken, count: broken } : store(ids));

const turns = async () => { for (let i = 0; i < 10; i++) await new Promise((next) => setImmediate(next)); };
const MARK = "-- next step --";
process.on("unhandledRejection", (error) => { logger.error(`unhandled ${String(error)}`); });

/** The bytes of a body: a text, `{hex}`, or a list of `[text, times]`. */
const bytes = (body: Json): Buffer =>
  body === undefined ? Buffer.alloc(0)
    : typeof body === "string" ? Buffer.from(body)
      : Array.isArray(body) ? Buffer.from(body.map(([text, times]: [string, number]) => text.repeat(times)).join(""))
        : Buffer.from(body.hex, "hex");

/** The body of a chunked answer. */
function dechunked(body: Buffer): Buffer {
  const parts: Buffer[] = [];
  for (let at = 0; ;) {
    const end = body.indexOf("\r\n", at);
    const size = end < 0 ? 0 : parseInt(body.subarray(at, end).toString(), 16);
    if (!size) return Buffer.concat(parts);
    parts.push(body.subarray(end + 2, end + 2 + size));
    at = end + 2 + size + 2;
  }
}

async function ask(step: Json, route: (req: http.IncomingMessage, res: http.ServerResponse) => boolean) {
  let read = false;
  const server = http.createServer((req, res) => {
    req.once("end", () => { read = true; });
    try {
      if (!route(req, res)) { res.writeHead(299); res.end(); }
    } catch (error) {
      DashboardServer.answerDispatchFailure(req, res, error);
    }
  });
  const [client, connection] = duplexPair();
  const got: Buffer[] = [];
  let over = false;
  client.on("data", (chunk) => got.push(chunk));
  client.on("end", () => { over = true; });
  client.on("error", () => { over = true; });
  let closed = false;
  connection.on("close", () => { closed = true; });
  server.emit("connection", connection);
  const body = bytes(step.body);
  const head = [`${step.method} ${step.url} HTTP/1.1`, "Host: 127.0.0.1", ...(step.headers ?? []).map(([k, v]: string[]) => `${k}: ${v}`),
    ...(step.body === undefined ? [] : [`Content-Length: ${body.length}`]), "Connection: close", "", ""].join("\r\n");
  client.write(Buffer.concat([Buffer.from(head, "latin1"), body]));
  while (!over && !closed && !(step.silent && read)) await new Promise((next) => setImmediate(next));
  await turns();
  const raw = Buffer.concat(got);
  client.destroy();
  connection.destroy();
  if (raw.length === 0) return closed ? "closed" : "silent";
  const split = raw.indexOf("\r\n\r\n");
  const [status, ...headers] = raw.subarray(0, split).toString("latin1").split("\r\n");
  const answered = headers.includes("Transfer-Encoding: chunked") ? dechunked(raw.subarray(split + 4)) : raw.subarray(split + 4);
  return [status, headers.filter((h) => !h.startsWith("Date: ")), short(unrooted(answered.toString("utf-8")))];
}

const logged = () => {
  const all = getLogRingBuffer();
  const from = all.map((e: Json) => e.message).lastIndexOf(MARK);
  return all.slice(from + 1).map((e: Json) => [e.level, e.message, e.meta ?? null]);
};
// Windows' separator is escaped inside JSON, and inside JSON inside JSON.
const escaped = (text: string) => JSON.stringify(text).slice(1, -1);
const unrooted = (text: string) =>
  [escaped(escaped(root)), escaped(root), root].reduce((out, spelling) => out.replaceAll(spelling, "<root>"), text);
const rooted = (value: Json) => JSON.parse(unrooted(JSON.stringify(value)));

/** Each answer and each list of log lines once; a step holds its place in the list. */
const seen: Json[] = [];
const places = new Map<string, number>();
const place = (value: Json): number => {
  const key = JSON.stringify(value);
  let at = places.get(key);
  if (at === undefined) { at = seen.push(value) - 1; places.set(key, at); }
  return at;
};
/** A long text stands as its digest. */
const short = (text: string) => (text.length > 2000 ? `sha256 ${createHash("sha256").update(text).digest("hex")}` : text);

const canvas = [];
for (const { name, table, steps } of canvasCases as Json[]) {
  const db = new Database(":memory:");
  if (table) db.exec(table);
  const storage = new CanvasStorage(db);
  identify([]);
  const taken = [];
  for (const step of steps) {
    logger.error(MARK);
    if (step.identities !== undefined) { identify(step.identities); taken.push(step); continue; }
    if (step.sql !== undefined) { db.exec(step.sql); taken.push(step); continue; }
    const answer = await ask(step, (req, res) => handleCanvasRoute(req.url!, req.method!, req, res, step.without ? undefined : storage));
    const logs = step.unlogged ? [] : logged();
    let rows: Json;
    if (["PUT", "DELETE"].includes(step.method)) {
      try {
        rows = db.prepare(`SELECT *, typeof(id) || ' ' || typeof(project_fingerprint) || ' ' || typeof(viewport) || ' ' || typeof(version)
          || ' ' || typeof(created_at) AS types FROM canvas_states ORDER BY rowid`).all();
      } catch { rows = null; }
    }
    taken.push({ ...step, answer: place(answer), ...(logs.length > 0 ? { logs: place(logs) } : {}), ...(rows === undefined ? {} : { rows: place(short(JSON.stringify(rows))) }) });
  }
  db.close();
  canvas.push({ name, ...(table ? { table } : {}), steps: taken });
}

const tables = canvasTables.map((table) => {
  const db = new Database(":memory:");
  db.exec(table);
  try {
    new CanvasStorage(db);
    return { table, error: null };
  } catch (error) {
    return { table, error: (error as Error).message };
  } finally {
    db.close();
  }
});

const reviews = [];
for (const { name, steps } of reviewCases as Json[]) {
  const project = join(root, "project");
  rmSync(project, { recursive: true, force: true });
  mkdirSync(project, { recursive: true });
  identify([]);
  const taken = [];
  for (const step of steps) {
    logger.error(MARK);
    if (step.identities !== undefined) { identify(step.identities); taken.push(step); continue; }
    if (step.files !== undefined) {
      for (const [path, text] of Object.entries(step.files) as [string, string | null][]) {
        const file = join(project, path);
        if (text === null) { rmSync(file, { force: true, recursive: true }); continue; }
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, text.replaceAll("<root>", escaped(root)));
      }
      taken.push(step);
      continue;
    }
    if (step.read !== undefined) {
      const got = step.read.map((path: string) => {
        try { return unrooted(readFileSync(join(project, path), "utf-8")); } catch { return null; }
      });
      taken.push({ ...step, got });
      continue;
    }
    const answer = await ask(step, (req, res) => handleChangeReviewRoute(req.url!, req.method!, req, res, step.without ? undefined : project));
    const logs = step.unlogged ? [] : rooted(logged());
    taken.push({ ...step, answer: place(answer), ...(logs.length > 0 ? { logs: place(logs) } : {}) });
  }
  reviews.push({ name, steps: taken });
}
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify({ now: NOW, canvas, tables, reviews, seen })}\n`);
process.exit(0);

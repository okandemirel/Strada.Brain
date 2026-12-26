// Records what the installed Bolt libraries make of a `response_url` that redirects, and what they
// say of a refused connection, against servers on loopback that this script plays. `record.mjs`
// cannot run this (its sandbox refuses to listen), so it runs by itself and lets connections to
// loopback through only. Names are resolved by the script, to the addresses a case gives, so the
// words do not depend on the machine's resolver:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-channels/F1-DIFF/slack-http.ts \
//     > rust/fixtures/sb-channels/F1-DIFF/slack-http.json
import dns from "node:dns";
import http from "node:http";
import net from "node:net";
import { createRequire } from "node:module";

/** What each invented name resolves to. */
const names: Record<string, string[]> = {
  "one.invalid": ["127.0.0.1"],
  "two.invalid": ["127.0.0.1", "127.0.0.2"],
  "owt.invalid": ["127.0.0.2", "127.0.0.1"],
  "twice.invalid": ["127.0.0.1", "127.0.0.1"],
};
const lookup = dns.lookup;
(dns as any).lookup = (host: string, options: any, done: any) => {
  const answer = typeof options === "function" ? options : done;
  const found = names[host]?.map((address) => ({ address, family: net.isIP(address) }));
  if (!found) return (lookup as any)(host, options, done);
  process.nextTick(() => (options?.all ? answer(null, found) : answer(null, found[0].address, found[0].family)));
};
const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const to: any = typeof first === "object" ? first : { port: first, host: args[1] };
  if (!["127.0.0.1", "::1", "localhost", ...Object.keys(names)].includes(to.host ?? "localhost")) {
    throw new Error(`no network: ${to.host}`);
  }
  return (connect as any).apply(this, args);
} as never;
for (const key of ["debug", "info", "warn", "error"] as const) console[key] = () => {};

const require = createRequire(import.meta.url);
const { App } = require("@slack/bolt");
const bolt = createRequire(require.resolve("@slack/bolt"));
const { WebClient } = bolt("@slack/web-api");
const quiet = { debug() {}, info() {}, warn() {}, error() {}, setLevel() {}, getLevel: () => "error", setName() {} };

/** `respond(message)` of a command's listener, as `App` makes it. */
async function respond(url: string, message: unknown): Promise<string> {
  const app = new App({
    authorize: async () => ({ botToken: "invented", botId: "B1", botUserId: "U0" }),
    receiver: { init() {}, start: async () => {}, stop: async () => {} },
    logger: quiet,
  });
  let told = "not asked";
  app.command("/brain", async ({ ack, respond }: any) => {
    await ack();
    told = await respond(message).then(
      () => "ok",
      (e: any) => `err ${e.message}`,
    );
  });
  const body = { command: "/brain", text: "", user_id: "U1", channel_id: "C1", team_id: "T1", response_url: url };
  await app.processEvent({ body, ack: async () => {} });
  return told;
}

/** The server's answer to each request in turn; the last goes on. `HERE` and `THERE` are its two hosts. */
type Answer = { status: number; location?: string };
const to = (status: number, location = "/b"): Answer => ({ status, location });
const ok: Answer = { status: 200 };
const redirects: { name: string; answers: Answer[] }[] = [
  ...[300, 301, 302, 303, 307, 308].map((status) => ({ name: `${status}`, answers: [to(status), ok] })),
  { name: "a relative location", answers: [to(307, "c/d?e=1"), ok] },
  { name: "another host", answers: [to(307, "THERE/b"), ok] },
  { name: "two in a row", answers: [to(307), to(303, "/c"), ok] },
  { name: "no location", answers: [{ status: 302 }] },
  { name: "a location that is no address", answers: [to(302, "http://[")] },
  { name: "an answer that fails", answers: [to(302), { status: 404 }] },
  { name: "twenty one", answers: [...Array(21).fill(to(307)), ok] },
  { name: "twenty two", answers: [to(307)] },
];

async function redirected(c: { name: string; answers: Answer[] }) {
  const asked: unknown[] = [];
  let at = 0;
  const server = http.createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      const h = request.headers;
      asked.push({
        request: `${request.method} ${request.url}`,
        host: String(h.host).split(":")[0],
        contentType: h["content-type"] ?? null,
        contentLength: h["content-length"] ?? null,
        referer: h.referer === undefined ? null : h.referer.replace(`:${port}`, ":PORT"),
        body,
      });
      const answer = c.answers[Math.min(at++, c.answers.length - 1)];
      const location = answer.location?.replace("THERE", `http://two.invalid:${port}`);
      response.writeHead(answer.status, location === undefined ? {} : { location });
      response.end();
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address() as net.AddressInfo;
  const told = await respond(`http://one.invalid:${port}/a`, { text: "hi", response_type: "ephemeral" });
  server.closeAllConnections();
  server.close();
  return { ...c, told, asked };
}

/** Port 1 of each name, where nothing listens. */
async function refused(host: string) {
  const web = new WebClient("invented", { slackApiUrl: `http://${host}:1/api/`, retryConfig: { retries: 0 }, logger: quiet });
  const api = await web.auth.test().then(
    () => "ok",
    (e: any) => e.message,
  );
  return { host, addresses: names[host] ?? [host.replace(/[[\]]/g, "")], api, respond: await respond(`http://${host}:1/a`, "hi") };
}

const out = { redirects: [] as unknown[], refused: [] as unknown[] };
for (const c of redirects) out.redirects.push(await redirected(c));
for (const host of ["one.invalid", "twice.invalid", "two.invalid", "owt.invalid", "127.0.0.1"]) out.refused.push(await refused(host));
process.stdout.write(JSON.stringify(out, null, 1) + "\n");
process.exit(0);

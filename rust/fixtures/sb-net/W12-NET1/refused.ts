// What the Bolt libraries say of a host none of whose addresses takes a connection, each failing
// its own way: the Web API, `respond` and Socket Mode's socket. Linux: connecting to a multicast
// or broadcast address is `ENETUNREACH` there, and a listener whose queue is full drops what
// comes, which `ETIMEDOUT` is made of (port 1 of 127.0.0.3, so it wants root). `sb-channels/tests/w12_net1_slack_refused.rs` plays it.
//
// It listens, so it is not run through `record.mjs`; only loopback and those addresses, which no
// packet reaches, are let through.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/refused.ts rust/fixtures/sb-net/W12-NET1/refused.json
import { spawn } from "node:child_process";
import dns from "node:dns";
import { writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire, syncBuiltinESMExports } from "node:module";
import net from "node:net";
import util from "node:util";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

const UNREACHABLE = ["224.0.0.1", "255.255.255.255"];
const CASES: Record<string, string[]> = {
  "unreachable.invalid": ["224.0.0.1"],
  "mixed.invalid": ["127.0.0.1", "224.0.0.1"],
  "dexim.invalid": ["224.0.0.1", "127.0.0.1"],
  "three.invalid": ["255.255.255.255", "127.0.0.1", "224.0.0.1"],
  "slow.invalid": ["127.0.0.3", "127.0.0.1"],
};

fence(
  (what: string) => new Error(`no network while recording (${what})`),
  ({ host }: { host?: string }) => host === "127.0.0.1" || (host ?? "") in CASES || UNREACHABLE.includes(host ?? ""),
  { listen: true },
);

const real = dns.lookup;
(dns as any).lookup = (host: string, options: any, done: any) => {
  const callback = typeof options === "function" ? options : done;
  const found = CASES[host];
  if (!found) return (real as any)(host, options, done);
  const all = typeof options === "object" && options.all;
  const answers = found.map((address) => ({ address, family: 4 }));
  process.nextTick(callback, null, ...(all ? [answers] : [found[0], 4]));
};
syncBuiltinESMExports();
// A listener that never accepts and whose queue is full: what comes to it is dropped.
const full = spawn("python3", ["-c", "import socket,time;s=socket.socket();s.bind(('127.0.0.3',1));s.listen(0);c=[socket.socket() for _ in range(3)];[x.setblocking(False) for x in c];[x.connect_ex(('127.0.0.3',1)) for x in c];print('full',flush=True);time.sleep(600)"], { stdio: ["ignore", "pipe", "inherit"] });
await new Promise((done) => full.stdout.once("data", done));
const require = createRequire(import.meta.url);
const bolt = createRequire(require.resolve("@slack/bolt"));
const { App } = require("@slack/bolt");
const { WebClient } = bolt("@slack/web-api");
const lines: string[] = [];
for (const method of ["debug", "info", "warn", "error"] as const) console[method] = (...args: unknown[]) => void lines.push(util.format(...args));
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

const api = http.createServer((request, response) => {
  request.resume();
  const method = request.url!.split("/").pop()!;
  const host = request.url!.split("/")[1]!;
  const body = method === "apps.connections.open" ? { ok: true, url: `ws://${host}:1/socket` } : { ok: true, user_id: "U0", bot_id: "B1" };
  response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(body));
});
await new Promise<void>((done) => api.listen(0, "127.0.0.1", done));
const port = (api.address() as net.AddressInfo).port;

const out: unknown[] = [];
for (const [host, addresses] of Object.entries(CASES)) {
  const client = new WebClient("invented", { slackApiUrl: `http://${host}:1/api/`, retryConfig: { retries: 0 } });
  const web = await client.auth.test().then(() => "ok", (e: Error) => e.message);
  // `respond`: a command whose `response_url` is on the host.
  const app = new App({ token: "invented", signingSecret: "invented", clientOptions: { slackApiUrl: `http://127.0.0.1:${port}/${host}/api/` } });
  let told = "";
  app.command("/brain", async ({ ack, respond }: any) => {
    await ack();
    await respond("hi").then(() => (told = "ok"), (e: Error) => (told = `err ${e.message}`));
  });
  await app.processEvent({ body: { command: "/brain", channel_id: "C1", response_url: `http://${host}:1/a` }, ack: async () => {} });
  // Socket Mode: what its console lines say of the socket that cannot be had.
  lines.length = 0;
  const socket = new App({ token: "invented", appToken: "invented", socketMode: true, clientOptions: { slackApiUrl: `http://127.0.0.1:${port}/${host}/api/` } });
  socket.start().catch(() => {});
  await sleep(1_500);
  void socket.stop();
  const socketLines = lines.filter((line) => line.includes("WebSocket")).slice(0, 2).map((line) => line.replace(/:\d+ WebSocket/u, ":{n} WebSocket"));
  out.push({ host, addresses, web, respond: told, socket: socketLines });
}
writeFileSync(process.argv[2]!, `${JSON.stringify(out, null, 1)}\n`);
full.kill();
process.exit(0);

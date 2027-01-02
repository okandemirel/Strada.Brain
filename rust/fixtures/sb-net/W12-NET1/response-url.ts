// What `respond` of `@slack/bolt` 4.6.0 makes of a `response_url` on plain http while the channel
// hands Bolt the proxy agent of `src/common/env-proxy.ts`, which is an `https.Agent`. The first
// address, a redirect from https, and hosts that NO_PROXY keeps off the proxy.
// `sb-channels/tests/w12_net1_slack_response_url.rs` plays the same.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
// The https server's certificate is nobody's, so the check of it is off.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC NODE_TLS_REJECT_UNAUTHORIZED=0 \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/response-url.ts rust/fixtures/sb-net/W12-NET1/response-url.json
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import http from "node:http";
import https from "node:https";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { envProxyAgent } from "../../../../src/common/env-proxy.js";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1" || host === "localhost", { listen: true });
const require = createRequire(import.meta.url);
const { App } = require("@slack/bolt");
console.warn = console.error = console.info = () => {};

const asked: string[] = [];
const serve = (scheme: string) => (request: http.IncomingMessage, response: http.ServerResponse) => {
  request.resume();
  asked.push(`${scheme} ${request.method} ${request.url}`);
  if (request.url!.startsWith("/api/")) return void response.writeHead(200, { "content-type": "application/json" }).end('{"ok":true,"user_id":"U0","bot_id":"B1"}');
  if (request.url === "/redirect") return void response.writeHead(307, { location: `http://127.0.0.1:${plainPort}/after` }).end();
  response.writeHead(200).end("ok");
};
const plain = http.createServer(serve("http"));
await new Promise<void>((done) => plain.listen(0, "127.0.0.1", done));
const plainPort = (plain.address() as AddressInfo).port;
const certs = mkdtempSync(path.join(os.tmpdir(), "response-url-"));
execFileSync("python3", [fileURLToPath(new URL("./certs.py", import.meta.url)), certs], { stdio: "inherit" });
const secure = https.createServer({ key: readFileSync(path.join(certs, "good.key")), cert: readFileSync(path.join(certs, "good.chain.pem")) }, serve("https"));
await new Promise<void>((done) => secure.listen(0, "127.0.0.1", done));
const securePort = (secure.address() as AddressInfo).port;

const mask = (text: string) => text.replaceAll(String(plainPort), "{plain}").replaceAll(String(securePort), "{secure}");
const cases: Array<{ name: string; noProxy: string; url: () => string }> = [
  { name: "plain http", noProxy: "", url: () => `http://127.0.0.1:${plainPort}/first` },
  { name: "plain http, a host NO_PROXY names", noProxy: "hooks.test", url: () => `http://localhost:${plainPort}/first` },
  { name: "https redirected to plain http", noProxy: "", url: () => `https://localhost:${securePort}/redirect` },
  { name: "https", noProxy: "", url: () => `https://localhost:${securePort}/first` },
];
const out: unknown[] = [];
for (const proxied of [true, false]) {
  for (const spec of cases) {
    asked.length = 0;
    // The proxy takes no connection: nothing here is to go through it.
    const agent = proxied ? envProxyAgent({ HTTPS_PROXY: "http://127.0.0.1:1", NO_PROXY: spec.noProxy }) : undefined;
    const app = new App({ token: "invented", signingSecret: "invented", ...(agent ? { agent } : {}), clientOptions: { slackApiUrl: `https://localhost:${securePort}/api/` } });
    let told = "";
    app.command("/brain", async ({ ack, respond }: any) => {
      await ack();
      await respond("hi").then(() => (told = "ok"), (e: Error) => (told = `err ${e.message}`));
    });
    await app.processEvent({ body: { command: "/brain", channel_id: "C1", response_url: spec.url() }, ack: async () => {} });
    out.push({ name: spec.name, proxied, noProxy: spec.noProxy, url: mask(spec.url()), told: mask(told), asked: asked.filter((line) => !line.includes("/api/")).map(mask) });
  }
}
writeFileSync(process.argv[2]!, `${JSON.stringify(out, null, 1)}\n`);
process.exit(0);

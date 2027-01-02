// What Slack's two clients say of a server that resets the connection in the TLS handshake.
// `sb-channels/tests/w12_net1_slack_tls.rs` plays the same server.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/slack-reset.ts rust/fixtures/sb-net/W12-NET1/slack-reset.json
import { writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import net from "node:net";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1" || host === "localhost", { listen: true });
const require = createRequire(import.meta.url);
const { WebClient } = require("@slack/web-api");
const { SocketModeClient } = createRequire(require.resolve("@slack/bolt"))("@slack/socket-mode");
const port = async (server: net.Server) => {
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return (server.address() as net.AddressInfo).port;
};
const resets = await port(net.createServer((socket) => void socket.on("error", () => {}).once("data", () => socket.resetAndDestroy())));
const api = await port(http.createServer((_request, response) => void response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ ok: true, url: `wss://localhost:${resets}/socket` }))));

const lines: string[] = [];
console.error = (...args: unknown[]) => void lines.push(args.join(" "));
console.warn = () => {};
const web = await new WebClient("invented", { slackApiUrl: `https://localhost:${resets}/api/`, retryConfig: { retries: 0 } }).auth.test().catch((error: Error) => error.message);
void new SocketModeClient({ appToken: "invented", clientOptions: { slackApiUrl: `http://127.0.0.1:${api}/api/` } }).start().catch(() => {});
await new Promise((done) => setTimeout(done, 1_000));
const socket = lines.map((line) => line.split("WebSocket error occurred: ")[1]).filter((line) => line !== undefined);
writeFileSync(process.argv[2]!, `${JSON.stringify({ web, socket }, null, 1)}\n`);
process.exit(0);

// What `@slack/web-api` makes of an answer marked `compress`, which its axios unpacks as gzip or
// zlib data. `sb-channels/tests/w12_net1_slack_compress.rs` plays the same bodies.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/compress.ts rust/fixtures/sb-net/W12-NET1/compress.json
import { writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import zlib from "node:zlib";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1", { listen: true });
const require = createRequire(import.meta.url);
const { WebClient } = createRequire(require.resolve("@slack/bolt"))("@slack/web-api");
console.warn = console.error = console.info = () => {};

const answer = Buffer.from(JSON.stringify({ ok: false, error: "invented_error" }));
const gzip = zlib.gzipSync(answer);
const deflate = zlib.deflateSync(answer);
const cases: Array<[string, string, Buffer]> = [
  ["compress over gzip", "compress", gzip],
  ["compress over zlib", "compress", deflate],
  ["x-compress", "x-compress", gzip],
  ["in capitals", "COMPRESS", deflate],
  ["two gzip members", "compress", Buffer.concat([zlib.gzipSync(answer.subarray(0, 10)), zlib.gzipSync(answer.subarray(10))])],
  ["cut short", "compress", gzip.subarray(0, gzip.length - 8)],
  ["not compressed", "compress", answer],
  ["empty", "compress", Buffer.alloc(0)],
];

const out: unknown[] = [];
for (const [name, encoding, body] of cases) {
  const server = http.createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "application/json", "content-encoding": encoding, "content-length": body.length }).end(body);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/api/`;
  const client = new WebClient("invented", { slackApiUrl: url, retryConfig: { retries: 0 } });
  const told = await client.auth.test().then((r: any) => `ok ${JSON.stringify(r)}`, (e: Error) => e.message);
  out.push({ name, encoding, body: body.toString("base64"), told });
  server.closeAllConnections();
  server.close();
}
writeFileSync(process.argv[2]!, `${JSON.stringify(out, null, 1)}\n`);
process.exit(0);

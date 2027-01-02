// The local provider: answers the replies of `plan.json` in order (the last one again), and
// appends each request to `requests.jsonl`. Runs outside the recording's fence.
import { appendFileSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";

const dir = process.argv[2];
const plan = JSON.parse(readFileSync(path.join(dir, "plan.json"), "utf8"));
const KEPT = ["accept", "authorization", "x-api-key", "anthropic-version", "anthropic-beta", "content-type", "user-agent"];
let served = 0;

const server = createServer((request, response) => {
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    const headers = Object.fromEntries(KEPT.filter((k) => request.headers[k] !== undefined).map((k) => [k, request.headers[k]]));
    appendFileSync(path.join(dir, "requests.jsonl"), `${JSON.stringify({ method: request.method, url: request.url, headers, body: Buffer.concat(chunks).toString("utf8") })}\n`);
    const reply = plan[Math.min(served++, plan.length - 1)] ?? { status: 599, body: "no reply planned" };
    if (reply.hang) return;
    response.writeHead(reply.status ?? 200, { "content-type": "application/json", ...reply.headers });
    response.end(reply.body);
  });
});
server.listen(0, "127.0.0.1", () => console.log(server.address().port));

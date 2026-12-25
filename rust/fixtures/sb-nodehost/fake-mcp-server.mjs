// A scripted MCP server over stdio: argv[2] is what to answer, argv[3] where every line received
// is written. The recording of the original and the replay against Rust both run it.
import { appendFileSync, readFileSync } from "node:fs";

const script = JSON.parse(readFileSync(process.argv[2], "utf8"));
const log = process.argv[3];
const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
const reply = (id, answer) => {
  if (answer === "exit") process.exit(3);
  if (answer === "silent") return;
  if (answer.big) send({ id, result: { content: [{ type: "text", text: "x".repeat(answer.big) }] } });
  else if (answer.error) send({ id, error: answer.error });
  else send({ id, result: answer.result });
};
const said = (id) => (script.textIds ? (script.textIds[id] ?? String(id)) : id);

let buffered = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffered += chunk;
  for (let at = buffered.indexOf("\n"); at >= 0; at = buffered.indexOf("\n")) {
    const line = buffered.slice(0, at);
    buffered = buffered.slice(at + 1);
    appendFileSync(log, `${line}\n`);
    const { id, method, params } = JSON.parse(line);
    if (id === undefined || method === undefined) continue;
    if (method === "initialize") {
      reply(said(id), script.init ?? {
        result: {
          protocolVersion: script.protocolVersion ?? "2025-11-25",
          capabilities: { tools: {} },
          serverInfo: { name: "fake", version: "1" },
        },
      });
    } else if (method === "tools/list") {
      for (const message of script.before ?? []) send(message);
      for (const text of script.noise ?? []) process.stdout.write(`${text}\n`);
      reply(said(id), script.list ?? { result: { tools: [] } });
    } else if (method === "tools/call") {
      reply(id, script.calls?.[params.name] ?? { error: { code: -32602, message: `unknown tool ${params.name}` } });
    } else {
      send({ id, error: { code: -32601, message: "Method not found" } });
    }
  }
});
process.stdin.on("end", () => {
  if (!script.stays) process.exit(0);
});
if (script.stays) {
  setTimeout(() => process.exit(0), 15_000);
  process.on("SIGTERM", () => {});
}
if (script.exitAtStart) process.exit(1);

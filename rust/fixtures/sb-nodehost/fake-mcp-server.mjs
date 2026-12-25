// A scripted MCP server over stdio: argv[2] is what to answer, argv[3] where every line received
// is written. The recording of the original and the replay against Rust both run it.
import { appendFileSync, readFileSync } from "node:fs";

const script = JSON.parse(readFileSync(process.argv[2], "utf8"));
const log = process.argv[3];
const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
const reply = (id, answer) => {
  if (answer === "exit") process.exit(3);
  if (answer === "silent") return;
  if (answer.error) send({ id, error: answer.error });
  else send({ id, result: answer.result });
};

let buffered = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffered += chunk;
  for (let at = buffered.indexOf("\n"); at >= 0; at = buffered.indexOf("\n")) {
    const line = buffered.slice(0, at);
    buffered = buffered.slice(at + 1);
    appendFileSync(log, `${line}\n`);
    const { id, method, params } = JSON.parse(line);
    if (id === undefined) continue;
    if (method === "initialize") {
      reply(id, script.init ?? {
        result: {
          protocolVersion: script.protocolVersion ?? "2025-11-25",
          capabilities: { tools: {} },
          serverInfo: { name: "fake", version: "1" },
        },
      });
    } else if (method === "tools/list") {
      reply(id, script.list ?? { result: { tools: [] } });
    } else if (method === "tools/call") {
      reply(id, script.calls?.[params.name] ?? { error: { code: -32602, message: `unknown tool ${params.name}` } });
    } else {
      send({ id, error: { code: -32601, message: "Method not found" } });
    }
  }
});
process.stdin.on("end", () => process.exit(0));
if (script.exitAtStart) process.exit(1);

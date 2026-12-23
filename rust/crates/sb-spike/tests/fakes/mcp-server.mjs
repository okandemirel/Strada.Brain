// A fake MCP server on stdio, for the spike. Before it answers a tool call it sends the client a
// notification and a ping, so that the client's handler is driven from outside.
import { createInterface } from "node:readline";

const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
let hello;
let call;

createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method === "initialize") {
    hello = message.params;
    send({
      id: message.id,
      result: {
        protocolVersion: hello.protocolVersion,
        capabilities: { tools: { listChanged: true } },
        serverInfo: { name: "fake", version: "0" },
      },
    });
  } else if (message.method === "tools/list") {
    send({ id: message.id, result: { tools: [{ name: "echo", inputSchema: { type: "object" } }] } });
  } else if (message.method === "tools/call") {
    call = message;
    send({ method: "notifications/tools/list_changed" });
    send({ id: "ping-1", method: "ping" });
  } else if (message.id === "ping-1") {
    const { name, version } = hello.clientInfo;
    send({
      id: call.id,
      result: {
        content: [{ type: "text", text: `${hello.protocolVersion} ${name}/${version} ${call.params.arguments.say}` }],
      },
    });
  }
});

// A local model endpoint (the OpenAI-compatible chat API). It answers from the last user message
// and keeps what it was asked. A message that holds `[[hold]]` is streamed up to the middle and
// waits there until the script releases it, so that nothing depends on time.
import { createServer } from "node:http";

export async function startSink() {
  const requests = [];
  const held = [];
  // After a release every later call passes, until the script arms the marker again.
  let passing = false;

  const textOf = (content) =>
    typeof content === "string" ? content : Array.isArray(content) ? content.map((part) => part.text ?? "").join("") : "";

  function answerFor(body) {
    const users = (body.messages ?? []).filter((m) => m.role === "user");
    const last = textOf(users.at(-1)?.content);
    const marker = /\[\[(\w+)\]\]/.exec(last)?.[1] ?? "";
    return { last, marker, text: marker === "hold" ? "The first half of a held answer. And the second half." : "Hello from the local sink. It streams in pieces." };
  }

  const server = createServer((req, res) => {
    let raw = "";
    req.on("data", (chunk) => (raw += chunk));
    req.on("end", () => {
      const body = raw === "" ? {} : JSON.parse(raw);
      if (req.method === "GET" && req.url.endsWith("/models")) {
        requests.push({ method: "GET", url: req.url });
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ object: "list", data: [{ id: "qwen3.6-plus", object: "model" }] }));
        return;
      }
      if (req.method !== "POST" || !req.url.endsWith("/chat/completions")) {
        requests.push({ method: req.method, url: req.url });
        res.writeHead(404).end();
        return;
      }
      const { last, marker, text } = answerFor(body);
      requests.push({ method: "POST", url: req.url, stream: body.stream === true, last, marker });
      const usage = { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 };
      if (body.stream !== true) {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ id: "c1", object: "chat.completion", model: body.model, choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }], usage }));
        return;
      }
      res.writeHead(200, { "content-type": "text/event-stream" });
      const send = (delta, finish = null) =>
        res.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", model: body.model, choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`);
      const pieces = text.match(/\S+\s*/g);
      const half = Math.ceil(pieces.length / 2);
      const finish = (from) => {
        for (const piece of pieces.slice(from)) send({ content: piece });
        send({}, "stop");
        res.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", model: body.model, choices: [], usage })}\n\n`);
        res.end("data: [DONE]\n\n");
      };
      send({ role: "assistant", content: "" });
      for (const piece of pieces.slice(0, half)) send({ content: piece });
      if (marker === "hold" && !passing) {
        const entry = { resume: () => finish(half), closed: false };
        res.on("close", () => (entry.closed = true));
        held.push(entry);
        return;
      }
      finish(half);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}/v1`,
    requests,
    held,
    arm() {
      passing = false;
    },
    release() {
      passing = true;
      for (const entry of held.splice(0)) if (!entry.closed) entry.resume();
    },
    close: () => new Promise((resolve) => (server.closeAllConnections(), server.close(resolve))),
  };
}

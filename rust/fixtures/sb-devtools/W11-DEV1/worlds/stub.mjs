// The OpenAI-compatible endpoint of one recorded case, in a process of its own: the recording
// process may not listen. argv: the case's replies (JSON). Prints its port, then one line for
// each request.
import http from "node:http";

const play = JSON.parse(process.argv[2]);

const server = http.createServer((req, res) => {
  let raw = "";
  req.setEncoding("utf8");
  req.on("data", (c) => { raw += c; });
  req.on("end", () => {
    const body = JSON.parse(raw || "{}");
    const tools = body.messages?.filter((m) => m.role === "tool").map((m) => m.content).join(" ") ?? "";
    const code = /\d{6}/.exec(tools)?.[0];
    const chosen = body.stream ? play.stream : tools ? play.after : body.tools?.length ? play.ask : play.completion;
    const hide = (text) => (code ? text.replaceAll(code, "<CODE>") : text);
    process.stdout.write(`${JSON.stringify({
      seen: {
        method: req.method,
        url: req.url,
        headers: {
          authorization: String(req.headers.authorization),
          "content-type": String(req.headers["content-type"]),
          session: Boolean(req.headers["x-opencode-session"]),
        },
        body: hide(raw),
      },
      reply: chosen,
    })}\n`);
    res.writeHead(chosen.status, { "content-type": chosen.type });
    res.end(code ? chosen.body.replaceAll("<CODE>", code) : chosen.body);
  });
});
server.listen(0, "127.0.0.1", () => process.stdout.write(`${server.address().port}\n`));

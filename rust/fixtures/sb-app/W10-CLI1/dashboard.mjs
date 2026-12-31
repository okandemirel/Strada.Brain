// A dashboard that answers from a table and writes down what it was asked. The table maps
// "METHOD /path" to answers, used in order, the last one for good.
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";

const [routesFile, logFile, portFile] = process.argv.slice(2);
const routes = JSON.parse(readFileSync(routesFile, "utf8"));
const server = createServer((request, response) => {
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    const key = `${request.method} ${request.url}`;
    const headers = request.headers;
    appendFileSync(logFile, `${JSON.stringify([
      key,
      headers["authorization"] ?? null,
      headers["x-strada-operator-token"] ?? null,
      headers["content-type"] ?? null,
      Buffer.concat(chunks).toString("utf8"),
    ])}\n`);
    const answers = routes[key] ?? [{ status: 404, body: { error: "not found" } }];
    const answer = answers.length > 1 ? answers.shift() : answers[0];
    if (answer.drop) return request.socket.destroy();
    response.writeHead(answer.status ?? 200, { "content-type": "application/json", connection: "close" });
    response.end(typeof answer.body === "string" ? answer.body : JSON.stringify(answer.body));
  });
});
server.listen(0, "127.0.0.1", () => writeFileSync(portFile, String(server.address().port)));

// The connections each `fetch` of the original makes to a server around a request that fails or is
// given up, and where the next request goes: npm undici's, the pinned transport, and Node's own.
// It listens, so it is not run through `record.mjs`:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-spare.ts <fixture>
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { Agent, fetch as agentFetch } from "undici";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

let connections: string[] = [];
const sockets: Socket[] = [];
const server = createServer((socket) => {
  sockets.push(socket);
  socket.on("error", () => {});
  const at = connections.push("") - 1;
  socket.on("data", (data) => {
    connections[at] += data.toString("latin1").split("\r\n")[0]!.startsWith("GET /after") ? "GET /after;" : "part of the first;";
    const line = data.toString("latin1").split("\r\n")[0]!;
    if (line.includes(" /hang-up ")) socket.destroy();
    if (line.includes(" /garbage ")) socket.write("garbage\r\n\r\n");
    if (line.includes(" /half ")) socket.end("HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nabc");
    if (line.includes(" /stall ")) socket.write("HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nabc");
    if (line.includes(" /whole ")) socket.write("HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\nabc");
    if (data.toString("latin1").startsWith("GET /after")) socket.write("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
  });
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));

const cases = [];
for (const client of ["pinned", "global"] as const) {
for (const [method, stated, body, path = "/first", then = "read"] of [
  ["POST", "9", "abc"],
  ["PUT", "4", ""],
  ["POST", "0", "abc"],
  ["GET", "3", undefined],
  ["POST", "3", "abc"],
  ["POST", "1", "abc"],
  ["POST", "5", "abc"],
  ["HEAD", "2", undefined],
  ["GET", undefined, undefined],
  ["POST", undefined, "abc"],
  ["GET", undefined, undefined, "/hang-up"],
  ["GET", undefined, undefined, "/garbage"],
  ["GET", undefined, undefined, "/half"],
  ["GET", undefined, undefined, "/stall"],
  ["GET", undefined, undefined, "/stall", "cancel"],
  ["GET", undefined, undefined, "/whole", "cancel"],
] as const) {
  connections = [];
  const agent = client === "pinned" ? new Agent() : null;
  const send = (agent === null ? fetch : agentFetch) as typeof agentFetch;
  const results = [];
  const open: number[] = [];
  for (const request of [{ path, method, headers: stated === undefined ? {} : { "content-length": stated }, body }, { path: "/after" }]) {
    try {
      const response = await send(`${origin}${request.path}`, { ...request, ...(agent === null ? {} : { dispatcher: agent }), signal: AbortSignal.timeout(500) });
      if (then === "cancel" && request.path !== "/after") {
        await response.body!.cancel();
        results.push("cancelled");
      } else results.push(await response.text());
    } catch (error) {
      results.push((error as { cause?: { code?: string }; name: string }).cause?.code ?? (error as Error).name);
    }
    await pause(100);
    open.push(connections.length);
  }
  cases.push({ client, path, then, method, stated: stated ?? null, body: body ?? null, results, open, connections: [...connections] });
  await agent?.destroy();
  for (const socket of sockets.splice(0)) socket.destroy();
  await pause(50);
}
}
writeFileSync(process.argv[2]!, `${JSON.stringify(cases, null, 2)}\n`);
server.close();
process.exit(0);

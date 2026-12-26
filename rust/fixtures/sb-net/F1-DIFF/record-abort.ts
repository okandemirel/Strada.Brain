// What a whole-body read gives when the request is aborted at each moment of an answer's life, over
// a local server that sends exactly the bytes of the case. It listens, so it is not run through
// `record.mjs`; with an empty environment:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-abort.ts <fixture>
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

const head = (extra: string, status = "200 OK") => `HTTP/1.1 ${status}\r\n${extra}connection: close\r\n\r\n`;
const answers: Record<string, { first: string; later?: string }> = {
  length: { first: `${head("content-length: 7\r\n")}{"a":1}` },
  chunked: { first: `${head("transfer-encoding: chunked\r\n")}7\r\n{"a":1}\r\n0\r\n\r\n` },
  "to the close": { first: `${head("")}{"a":1}` },
  empty: { first: head("content-length: 0\r\n") },
  "no content": { first: head("", "204 No Content") },
  "half, then the rest": { first: `${head("content-length: 7\r\n")}{"a`, later: `":1}` },
};
const moments = ["at once", "a turn later", "an immediate later", "after it arrived", "reading", "a turn into the read", "an immediate into the read", "after the read"];
const reads = ["text", "json", "arrayBuffer", "reader"];

const sockets: Socket[] = [];
const server = createServer((socket) => {
  sockets.push(socket);
  socket.on("error", () => {});
  socket.once("data", (data) => {
    const answer = answers[decodeURIComponent(data.toString("latin1").split(" ")[1]!.slice(1))]!;
    socket.write(answer.first);
    if (answer.later !== undefined) setTimeout(() => socket.end(answer.later), 60);
    else socket.end();
  });
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const port = (server.address() as AddressInfo).port;
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");

const readers: Record<string, (r: Response) => Promise<unknown>> = {
  text: (r) => r.text(),
  json: (r) => r.json(),
  arrayBuffer: async (r) => Buffer.from(await r.arrayBuffer()).toString("utf8"),
  reader: async (r) => {
    if (r.body === null) return null;
    const reader = r.body.getReader();
    const parts: Uint8Array[] = [];
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return Buffer.concat(parts).toString("utf8");
      parts.push(value);
    }
  },
};
const settle = async (p: Promise<unknown>) => {
  try {
    return { ok: (await p) ?? null };
  } catch (err) {
    if (typeof err === "string") return { err: { name: "string", message: err } };
    return { err: { name: (err as Error).name, message: (err as Error).message } };
  }
};

const cases: unknown[] = [];
for (const answer of Object.keys(answers)) {
  for (const moment of moments) {
    // Whether the close has been read by then is the network's timing.
    if (answer === "to the close" && moment === "an immediate into the read") continue;
    for (const read of reads) {
      for (const reason of moment === "after it arrived" || moment === "reading" ? [null, "why"] : [null]) {
        const controller = new AbortController();
        const abort = () => (reason === null ? controller.abort() : controller.abort(reason));
        const response = await fetch(`http://127.0.0.1:${port}/${encodeURIComponent(answer)}`, { signal: controller.signal });
        if (moment === "at once") abort();
        if (moment === "a turn later") await 0, abort();
        if (moment === "an immediate later") await new Promise((r) => setImmediate(r)), abort();
        if (moment === "after it arrived") await new Promise((r) => setTimeout(r, 150)), abort();
        const reading = settle(readers[read]!(response));
        if (moment === "reading") abort();
        if (moment === "a turn into the read") await 0, abort();
        if (moment === "an immediate into the read") await new Promise((r) => setImmediate(r)), abort();
        const outcome = await reading;
        if (moment === "after the read") abort();
        cases.push({ answer, moment, read, reason, ...outcome });
      }
    }
  }
}
// How many turns into a read the abort still reaches it, with the body already there.
const turns: unknown[] = [];
for (const answer of ["length", "chunked", "to the close", "empty"]) {
  for (const read of ["text", "json", "arrayBuffer", "reader", "chunk, then read"]) {
    for (let turn = 0; turn <= 16; turn++) {
      const controller = new AbortController();
      const response = await fetch(`http://127.0.0.1:${port}/${encodeURIComponent(answer)}`, { signal: controller.signal });
      await new Promise((r) => setTimeout(r, 40));
      let reading: Promise<unknown>;
      if (read === "chunk, then read") {
        const reader = response.body!.getReader();
        const first = await reader.read();
        for (let n = 0; n < turn; n++) await 0;
        controller.abort();
        reading = settle(reader.read().then((r) => (r.done ? "done" : "more")));
        turns.push({ answer, read, turn, first: !first.done, ...(await (reading as Promise<object>)) });
        continue;
      }
      reading = settle(readers[read]!(response));
      for (let n = 0; n < turn; n++) await 0;
      controller.abort();
      turns.push({ answer, read, turn, ...(await (reading as Promise<object>)) });
    }
  }
}
server.close();
for (const socket of sockets) socket.destroy();
writeFileSync(process.argv[2]!, `${JSON.stringify({ answers, cases, turns })}\n`);
process.exit(0);

// The `code` of what npm undici's `fetch`, the pinned transport of the original, throws when the
// request is stopped. It listens, so it is not run through `record.mjs`:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-pinned-code.ts <fixture>
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { Agent, fetch } from "undici";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

const sockets: Socket[] = [];
const server = createServer((socket) => void sockets.push(socket));
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
const agent = new Agent();
const signals: Record<string, () => AbortSignal> = {
  abort: () => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(), 20);
    return controller.signal;
  },
  "aborted before": () => AbortSignal.abort(),
  timeout: () => (setTimeout(() => {}, 200), AbortSignal.timeout(20)),
};
const cases = [];
for (const [stopped, signal] of Object.entries(signals)) {
  const error = await fetch(url, { dispatcher: agent, signal: signal() }).then(
    () => null,
    (err: Error & { code?: unknown }) => ({ name: err.name, message: err.message, code: err.code ?? null }),
  );
  cases.push({ stopped, ...error });
}
writeFileSync(process.argv[2]!, `${JSON.stringify(cases, null, 2)}\n`);
server.close();
for (const socket of sockets) socket.destroy();
await agent.destroy();
process.exit(0);

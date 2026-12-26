// What an `https.request` over `envProxyAgent` fails with when the proxy closes after its 200, by
// when it closes, and what that request and a `fetch` fail with when the connection is reset during
// the handshake. It listens, so it is not run through `record.mjs`:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-hang-up.ts <fixture>
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import https from "node:https";
import { envProxyAgent } from "../../../../src/common/env-proxy.js";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

async function record() {
  const servers = [];
  const modes = ["one write", "end call", "a tick later", "10ms later", "after the hello", "destroy at once", "reset after the hello"];
  for (const mode of modes) {
    const server = createServer((s) => {
      s.on("error", () => {});
      s.once("data", () => {
        const ok = "HTTP/1.1 200 Connection established\r\n\r\n";
        if (mode === "one write") s.end(ok);
        else if (mode === "end call") s.write(ok), s.end();
        else if (mode === "a tick later") s.write(ok), setImmediate(() => s.end());
        else if (mode === "10ms later") s.write(ok), setTimeout(() => s.end(), 10);
        else if (mode === "destroy at once") s.write(ok), s.destroy();
        else if (mode === "reset after the hello") s.write(ok), s.once("data", () => s.resetAndDestroy());
        else s.write(ok), s.once("data", () => s.end());
      });
    });
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    servers.push({ mode, server });
  }
  const origins = [];
  for (const mode of ["fetch, reset after the hello", "fetch, end after the hello"]) {
    const server = createServer((s) => {
      s.on("error", () => {});
      s.once("data", () => (mode.includes("reset") ? s.resetAndDestroy() : s.end()));
    });
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    origins.push({ mode, server });
  }
  fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
  const cases = [];
  for (const { mode, server } of servers) {
    const agent = envProxyAgent({ HTTPS_PROXY: `http://127.0.0.1:${(server.address() as AddressInfo).port}` })!;
    const said = new Set<string>();
    for (let i = 0; i < 40; i++) {
      said.add(
        await new Promise<string>((done) => {
          const request = https.request({ host: "origin.test", port: 443, agent }, () => done("response"));
          request.on("error", (error) => done(error.message));
          request.end();
        }),
      );
    }
    if (said.size !== 1) throw new Error(`${mode}: ${[...said].join(" | ")}`);
    cases.push({ mode, message: [...said][0] });
    agent.destroy();
    server.close();
  }
  for (const { mode, server } of origins) {
    const error = await fetch(`https://127.0.0.1:${(server.address() as AddressInfo).port}/`).catch((e: Error) => e);
    const { message, syscall = null } = (error as Error).cause as Error & { syscall?: string };
    cases.push({ mode, message, syscall });
    server.close();
  }
  writeFileSync(process.argv[2]!, `${JSON.stringify(cases, null, 2)}\n`);
  process.exit(0);
}
void record();

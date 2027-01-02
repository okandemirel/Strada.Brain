// What `strada daemon` puts on the wire to a dashboard, byte for byte, and what it says when the
// connection is refused, cut in the middle of an answer or closed without one.
//
// Not through `record.mjs`, whose fence refuses every socket; this one lets loopback through:
//
//   SB_REPLAY_OUT=rust/fixtures/sb-app/W12-APP1/wire.json node --import tsx \
//     --import ./rust/fixtures/sb-app/W12-APP1/wire-fence.mjs rust/fixtures/sb-app/W12-APP1/wire.ts
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { operatorCredentialPath, publishOperatorCredential } from "../../../../src/core/operator-credential.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/wire");
// A home of its own: the CLI reads its configuration and writes beneath it.
const home = realpathSync(mkdtempSync(join(tmpdir(), "sb-replay-")));
const root = join(home, "root");
mkdirSync(root);

type Mode = "answers" | "cut" | "closed" | "refused";

async function run(args: string[], mode: Mode) {
  const requests: string[] = [];
  const server = createServer((socket) => {
    let heard = Buffer.alloc(0);
    socket.on("error", () => {});
    socket.on("data", (data) => {
      heard = Buffer.concat([heard, data]);
      const text = heard.toString("latin1");
      const end = text.indexOf("\r\n\r\n");
      if (end < 0) return;
      const length = Number(/\r\ncontent-length: (\d+)\r\n/i.exec(text)?.[1] ?? 0);
      if (text.length < end + 4 + length) return;
      requests.push(text);
      if (mode === "closed") socket.destroy();
      else if (mode === "cut") socket.end("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}");
      else socket.end("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const port = (server.address() as AddressInfo).port;
  if (mode === "refused") await new Promise((resolve) => server.close(resolve));
  await publishOperatorCredential(operatorCredentialPath(root, process.cwd()), {
    baseUrl: `http://127.0.0.1:${port}`,
    pid: 1,
    token: "t".repeat(43),
  });
  const child = spawn(process.execPath, ["--import", "tsx", "src/index.ts", ...args], {
    env: {
      PATH: process.env["PATH"],
      NODE_OPTIONS: process.env["NODE_OPTIONS"],
      HOME: home,
      TZ: "UTC",
      STRADA_HOME: root,
      STRADA_SOURCE_CHECKOUT: "false",
      ANTHROPIC_API_KEY: "invented",
      PROVIDER_CHAIN: "claude",
      UNITY_PROJECT_PATH: home,
      DASHBOARD_ENABLED: "true",
      DASHBOARD_PORT: String(port),
      WEBSOCKET_DASHBOARD_AUTH_TOKEN: "bearer-of-a-test",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "";
  let err = "";
  child.stdout.on("data", (data) => (out += data));
  child.stderr.on("data", (data) => (err += data));
  const code = await new Promise<number | null>((resolve) => child.on("close", resolve));
  if (mode !== "refused") await new Promise((resolve) => server.close(resolve));
  const mask = (text: string) => text.split(String(port)).join("<port>").split(home).join("<home>");
  return { code, out: mask(out), err: mask(err), requests: requests.map(mask) };
}

const commands: Record<string, string[]> = {
  status: ["daemon", "status"],
  "budget reset": ["daemon", "budget", "reset"],
};
for (const [name, args] of Object.entries(commands)) {
  for (const mode of ["answers", "cut", "closed", "refused"] as const) {
    await rec.caseAsync(`${name}, ${mode}`, "wire", { args, mode }, () => run(args, mode));
  }
}
rec.write();
rmSync(home, { recursive: true, force: true });

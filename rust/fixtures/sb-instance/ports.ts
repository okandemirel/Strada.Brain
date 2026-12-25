// Records what the system decides: the port probe and the real `process.kill`. The recording
// sandbox refuses `listen`, so this one runs under plain Node and uses the loopback only:
//
//   SB_REPLAY_OUT=rust/fixtures/sb-instance/ports.json node --import tsx rust/fixtures/sb-instance/ports.ts
import { createServer, type Server } from "node:net";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { isTcpPortBusy, stopRuntimeProcesses, waitForPortFree } from "../../../src/core/runtime-lifecycle.js";
import { DEAD } from "./world.js";

const record = recorder("sb-instance/ports");
const server: Server = createServer();
await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
const busy = (server.address() as { port: number }).port;

/** A port of -1000 stands for the busy one. */
const probes: Array<{ port: number; host?: string }> = [
  { port: -1000 }, { port: -1000, host: "127.0.0.1" }, { port: -1000, host: "" }, { port: 0 }, { port: 0, host: "" },
  { port: -1 }, { port: 65536 }, { port: 1.5 }, { port: Number.NaN }, { port: Infinity },
  { port: 8, host: "192.0.2.1" }, { port: 0, host: "192.0.2.1" }, { port: 0, host: "x".repeat(300) },
];
for (const [i, input] of probes.entries()) {
  await record.caseAsync(`probe ${i}`, "probe", input, () => isTcpPortBusy(input.port === -1000 ? busy : input.port, input.host));
}
const waits = [{ port: -1000, timeoutMs: 30, pollMs: 10 }, { port: 0, timeoutMs: 30, pollMs: 10 }, { port: -1, timeoutMs: 30, pollMs: 10 }, { port: -1000, timeoutMs: 0, pollMs: 10 }, { port: 0, timeoutMs: -5, pollMs: 10 }];
for (const [i, input] of waits.entries()) {
  await record.caseAsync(`wait ${i}`, "wait", input, () => waitForPortFree(input.port === -1000 ? busy : input.port, input.timeoutMs, input.pollMs));
}
for (const pid of [DEAD, 1.5, 1e10, Number.NaN]) {
  await record.caseAsync(`kill ${pid}`, "kill", { pid }, async () => {
    const result = await stopRuntimeProcesses([{ pid, cwd: null, command: "x" }]);
    return [result.stopped.length, result.failed.length, result.alreadyStopped.length];
  });
}
server.close();
record.write();

// The original as a peer of the Rust tests: it reads one command a line from stdin and answers
// each with one line of JSON, holding its locks between them.
import { createInterface } from "node:readline";
import { acquireRuntimeLock, readRuntimeLockHolder, type AcquireResult } from "../../../src/core/runtime-lock.js";
import { publishOperatorCredential, readOperatorCredential, withdrawOperatorCredential } from "../../../src/core/operator-credential.js";

let held: AcquireResult | undefined;
let published = "";
process.stdout.write("ready\n");
for await (const line of createInterface({ input: process.stdin })) {
  const [op, a, b] = JSON.parse(line) as [string, string, string];
  let answer: unknown = null;
  if (op === "acquire") {
    held = await acquireRuntimeLock({ installRoot: a, configRoot: b, channelType: "node" });
    answer = held.acquired ? { acquired: true, pid: process.pid } : { acquired: false, holder: held.holder, local: held.local };
  } else if (op === "release") {
    if (held?.acquired) await held.release();
  } else if (op === "holder") {
    answer = await readRuntimeLockHolder({ installRoot: a, configRoot: b });
  } else if (op === "publish") {
    published = await publishOperatorCredential(a, { baseUrl: "http://127.0.0.1:3100", pid: process.pid, token: "n".repeat(43) });
    answer = published;
  } else if (op === "read") {
    answer = await readOperatorCredential(a);
  } else if (op === "withdraw") {
    answer = await withdrawOperatorCredential(a, b ?? published);
  }
  process.stdout.write(`${JSON.stringify(answer)}\n`);
}
process.exit(0);

// The original's side of `sb-orchestrate/tests/crash_delegation.rs`: one delegation per line, over
// the stores in the folder the line names. Every durable write of the lease is a crash point.
import { point } from "../../../crates/sb-replay/node/crash.mjs";
import { resolve } from "node:path";
import { createInterface } from "node:readline";
import { quietLog, run } from "./world.js";

quietLog("/dev/null");
// The log's console lines carry the clock: only the answers go out.
const answer = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write = (() => true) as typeof process.stdout.write;
let index = 0;
const lines = createInterface({ input: process.stdin });
for await (const line of lines) {
  const [folder, scenario] = JSON.parse(line);
  answer(`${JSON.stringify(await run(scenario, index++, resolve(folder), { point }))}\n`);
}
process.exit(0);

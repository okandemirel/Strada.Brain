// Records W4-RET2's scenarios on the original.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET2/record.ts \
//     rust/fixtures/sb-retrieval/W4-RET2/cases.json
// With SB_SEED set only the random cases are drawn, from that seed.
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import * as pure from "./record-pure.js";
import * as world from "./world.js";
import { fixedPure, randomPure, fixedProviders, fixedWorlds, randomWorlds } from "./inputs.js";

const src = "../../../../src";
const { createLogger, getLogRingBuffer } = await import(`${src}/utils/logger.js`);
const logger = createLogger("debug", join(process.env.HOME!, "record.log"));
for (const transport of logger.transports) {
  if ((transport as any).name === "console" || transport.constructor.name === "Console") transport.silent = true;
}

// The ring takes the logger's first line late.
logger.debug("recording");
await new Promise(setImmediate);

const rec = recorder("W4-RET2");
const seed = process.env.SB_SEED;
const rnd = random(Number(seed ?? 11));

const pureCases: [string, string, any][] = seed === undefined ? [...fixedPure(), ...randomPure(rnd, 30)] : randomPure(rnd, 120);
for (const [name, op, input] of pureCases) {
  if (op === "resolve") await rec.caseAsync(`${seed ?? "s"}-${name}`, op, input, () => world.resolve(input));
  else rec.case(`${seed ?? "s"}-${name}`, op, input, () => (pure as any)[op](input));
}
if (seed === undefined) {
  for (const [name, op, input] of fixedProviders()) {
    await rec.caseAsync(name, op, input, () => (world as any)[op](input, getLogRingBuffer));
  }
}
const worlds = seed === undefined ? [...fixedWorlds(), ...randomWorlds(rnd, 8)] : randomWorlds(rnd, 40);
// The pure cases' log lines are still on their way to the ring.
await new Promise((resolve) => setTimeout(resolve, 50));
for (const [name, op, input] of worlds) {
  await rec.caseAsync(`${seed ?? "s"}-${name}`, op, input, () => (world as any)[op](input, getLogRingBuffer));
}
rec.write();

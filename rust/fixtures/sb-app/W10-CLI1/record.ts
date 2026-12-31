// The cases of `strada daemon`, `ledger` (`learning`), `metrics`, `cross-session` and `skill`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-CLI1/record.ts \
//     rust/fixtures/sb-app/W10-CLI1/cli.json
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { daemonCases } from "./cases-daemon.js";
import { learningCases } from "./cases-learning.js";
import { skillCases } from "./cases-skill.js";
import { run, type Setup } from "./harness.js";

const record = recorder("sb-app/W10-CLI1");
const queued: Array<[string, Setup]> = [];
const add = (name: string, setup: Setup): void => {
  if (queued.some(([had]) => had === name)) throw new Error(`two cases named ${name}`);
  queued.push([name, setup]);
};
daemonCases(add);
learningCases(add);
skillCases(add);

let next = 0;
const done: unknown[] = new Array(queued.length);
await Promise.all(
  Array.from({ length: 4 }, async () => {
    while (next < queued.length) {
      const at = next;
      next += 1;
      done[at] = await run(queued[at]![1]);
    }
  }),
);
queued.forEach(([name, setup], at) => record.case(name, "cli", [setup], () => done[at]));
record.write();

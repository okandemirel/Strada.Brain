// The held-out cases: the inputs of the port's checker.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-CLI1/held-out-record.ts \
//     rust/fixtures/sb-app/W10-CLI1/held-out.json
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { daemonHeldOut } from "./held-out-daemon.js";
import { learningHeldOut } from "./held-out-learning.js";
import { skillHeldOut } from "./held-out-skill.js";
import { run, type Setup } from "./harness.js";

const record = recorder("sb-app/W10-CLI1");
const queued = new Map<string, Setup>();
const add = (name: string, setup: Setup): void => {
  if (queued.has(name)) throw new Error(`two cases named ${name}`);
  queued.set(name, setup);
};
daemonHeldOut((name, setup) => add(`daemon ${name}`, setup));
learningHeldOut((name, setup) => add(name, setup));
skillHeldOut((name, setup) => add(`skill ${name}`, setup));

const cases = [...queued];
const done: unknown[] = new Array(cases.length);
let next = 0;
await Promise.all(
  Array.from({ length: 4 }, async () => {
    while (next < cases.length) {
      const at = next;
      next += 1;
      done[at] = await run(cases[at]![1]).catch((error: unknown) => {
        throw new Error(`${cases[at]![0]}: ${String(error)}`);
      });
    }
  }),
);
cases.forEach(([name, setup], at) => record.case(name, "cli", [setup], () => done[at]));
record.write();

// The recordings of sb-proc. Without SB_SEED: the listed scenarios and a first set of random
// ones. With SB_SEED=<n>: random scripted scenarios only, drawn from that seed.
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { real, scripted, randomScripted } from "./scenarios.js";
import { runReal, runScripted } from "./world.js";

const seed = process.env["SB_SEED"];
const record = recorder("sb-proc/scenarios");

if (seed === undefined) {
  // Real commands run side by side; each has its own folder.
  const results: unknown[] = new Array(real.length);
  let at = 0;
  await Promise.all(Array.from({ length: 6 }, async () => {
    while (at < real.length) {
      const i = at++;
      results[i] = await runReal(real[i]![1]);
    }
  }));
  for (const [i, [name, scenario]] of real.entries()) {
    record.case(name, "real", scenario, () => results[i]);
  }
}
// Scripted ones patch globals: one at a time.
for (const [name, scenario] of seed === undefined
  ? [...scripted, ...randomScripted(7, 250)]
  : randomScripted(Number(seed), 600)) {
  const result = await runScripted(scenario);
  record.case(`scripted ${name}`, "scripted", scenario, () => result);
}
record.write();

// Records scenarios on the two stores of `src/rag`.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET1/record-stores.ts \
//     rust/fixtures/sb-retrieval/W4-RET1/stores.json
// With SB_SEED set only the random scenarios are drawn, from that seed.
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { world, type Step } from "./world.js";
import { overlapSteps, randomSteps } from "./random-steps.js";
import { fixedScenarios } from "./fixed-scenarios.js";

const rec = recorder("W4-RET1");
const seed = process.env.SB_SEED;
if (seed === undefined) {
  for (const [name, steps] of fixedScenarios()) {
    await rec.caseAsync(name, "world", { steps: steps }, () => world(steps));
  }
}
const rnd = random(Number(seed ?? 7));
for (let i = 0; i < (seed === undefined ? 60 : 150); i++) {
  const steps: Step[] = randomSteps(rnd, i % 3 === 0 ? "flat" : "hnsw");
  await rec.caseAsync(`random-${seed ?? 7}-${i}`, "world", { steps }, () => world(steps));
}
const apart = random(Number(seed ?? 7) + 1);
for (let i = 0; i < (seed === undefined ? 24 : 150); i++) {
  const steps = overlapSteps(apart);
  await rec.caseAsync(`overlap-${seed ?? 7}-${i}`, "world", { steps }, () => world(steps));
}
rec.write();

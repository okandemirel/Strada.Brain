// Records the original's bundled skills and create_skill.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-extensions/W7-EXT2/record.ts \
//     rust/fixtures/sb-extensions/W7-EXT2/cases.json
// SB_SEED=n draws other generated inputs; `heldout.json` is of seed 20261225, drawn after the
// port was written.
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { cases } from "./inputs.js";
import { run } from "./world.js";

const record = recorder("sb-extensions/W7-EXT2");
const seed = Number(process.env.SB_SEED ?? 1);
let count = 0;
for (const [op, input] of cases(random(seed), process.env.SB_SEED !== undefined)) {
  await record.caseAsync(`${op}-${count++}`, op, input, () => run[op]!(input));
}
record.write();

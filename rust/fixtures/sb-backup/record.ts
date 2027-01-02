// Records `src/core/database-backup.ts` and `scripts/restore.mjs` in scenarios: an installation
// built step by step, the command lines run in it, and what they printed and left on disk. `$T`
// stands for the scenario's folder.
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { scenarios } from "./scenarios.js";
import { world, type Step } from "./world.js";

const record = recorder("sb-backup/scenarios");

for (const [name, steps] of scenarios) {
  await record.caseAsync(name, "scenario", steps, async () => {
    const w = world();
    const seen: unknown[] = [];
    try {
      for (const [at, step] of (steps as Step[]).entries()) {
        const got = await w.step(step, (steps as Step[]).slice(at + 1));
        if (got !== undefined) seen.push(got);
      }
      return seen;
    } finally {
      w.end();
    }
  });
}
record.write();

// Records the hand-written cases from the original.
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { exchange, pure, stop } from "./calls.js";
import { credentials, exchanges, pureCases, scenarios, stops } from "./cases.js";
import { world, type Step } from "./world.js";

const record = recorder("sb-instance/cases");

export async function scenario(name: string, steps: Step[]): Promise<void> {
  await record.caseAsync(name, "scenario", steps, async () => {
    const w = world();
    try {
      return await w.run(steps);
    } finally {
      await w.end();
    }
  });
}

for (const [name, steps] of scenarios) await scenario(name, steps);
for (const [i, text] of credentials.entries()) await scenario(`credential ${i}`, [["write", "credential", text], ["read"]]);
for (const [i, x] of exchanges.entries()) await record.caseAsync(`exchange ${i}`, "exchange", x, () => exchange(x));
for (const [i, s] of stops.entries()) await record.caseAsync(`stop ${i}`, "stop", s, () => stop(s));
for (const [i, [op, input]] of pureCases.entries()) record.case(`${op} ${i}`, op, input, () => pure[op as keyof typeof pure](input as never));
record.write();

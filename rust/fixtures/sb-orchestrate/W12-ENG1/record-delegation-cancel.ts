// Records whole delegations of the original with a cancel or a shutdown while the sub-agent's
// orchestrator is disposed, and in the grace wait after an abort. Run through record.mjs.
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { quietLog, run, seam, type Scenario } from "../W8-DEL1/world.js";

const { Orchestrator } = await import("../../../../src/agents/orchestrator.js");
const dispose = Orchestrator.prototype.dispose;
Orchestrator.prototype.dispose = function (this: InstanceType<typeof Orchestrator>) {
  seam("dispose");
  return dispose.call(this);
};

const scratch = mkdtempSync(join(tmpdir(), "w12-del-"));
quietLog(join(scratch, "strada.log"));

const ran = { written: ["Assets/A.cs"] };
const one = [{ type: "code_review" }];
const short = [{ name: "code_review", tier: "cheap", timeoutMs: 5000, maxIterations: 4 }];
const scenarios: Scenario[] = [];
for (const how of ["cancel", "shutdown"] as const) {
  scenarios.push({ name: `${how} at dispose`, calls: one, lease: ran, inject: { at: "dispose", how } });
  scenarios.push({ name: `${how} at dispose of a failing run`, calls: one, lease: { written: [] }, answers: [{ status: 400 }], inject: { at: "dispose", how } });
}
// A provider that does not hear the abort: the run is out of time at 5 s and is waited for.
const deaf = { calls: one, types: short, answers: [{ hang: true, deaf: true }], lease: ran };
scenarios.push({ name: "a run that outlives its grace", ...deaf });
scenarios.push({ name: "cancel in the grace wait", ...deaf, cancelAtMs: 20_000 });
scenarios.push({ name: "shutdown in the grace wait", ...deaf, shutdownAtMs: 20_000 });
// The caller's own cancel starts the grace wait; a shutdown then arrives inside it.
scenarios.push({ name: "shutdown in the grace wait after a cancel", ...deaf, cancelAtMs: 2000, shutdownAtMs: 20_000 });

const record = recorder("W12-ENG1 delegation cancel");
for (const [index, scenario] of scenarios.entries()) {
  console.error(`# ${scenario.name}`);
  const folder = join(scratch, `scenario-${index}`);
  mkdirSync(folder);
  await record.caseAsync(scenario.name, "delegate", scenario, () => run(scenario, index, folder));
}
record.write();
process.exit(0);

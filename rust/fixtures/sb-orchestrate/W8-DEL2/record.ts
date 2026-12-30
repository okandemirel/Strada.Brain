// node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-orchestrate/W8-DEL2/record.ts rust/fixtures/sb-orchestrate/W8-DEL2/manager.json
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { quietLog, run } from "./world.js";
import { scenarios } from "./scenarios.js";

const scratch = mkdtempSync(join(tmpdir(), "w8-del2-"));
quietLog(join(scratch, "record.log"));
const record = recorder("W8-DEL2 agent manager");
let index = 0;
for (const scenario of scenarios) {
  await record.caseAsync(scenario.name, "scenario", scenario, () => run(scenario, index++, scratch));
}
record.write();
rmSync(scratch, { recursive: true, force: true });
process.exit(0);

// Records the vault and Obsidian tools of `src/agents/tools` at their public surface.
import { pin, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { cases } from "./cases.js";
import { describe, run, toolNames } from "./world.js";

pin({ now: 1_700_000_000_000 });
const record = recorder("sb-tools/W6-TOOL2/vault");
for (const name of toolNames) record.case(`${name}: meta`, "meta", { tool: name }, () => describe(name));
for (const [name, scenario] of cases) await record.caseAsync(name, "call", scenario, () => run(scenario));
record.write();

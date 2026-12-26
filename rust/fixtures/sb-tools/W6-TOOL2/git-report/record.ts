// Records the git, self-report and personality tools of `src/agents/tools` at their public surface.
import { join } from "node:path";
import { recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../../src/utils/logger.js";
import { gitCases, limiterCases, reportCases, sectionCases } from "./cases.js";
import { gitTools, runGitScenario } from "./git-world.js";
import { describe, runLimiter, runReportScenario, runSection } from "./report-world.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const record = recorder("sb-tools/W6-TOOL2/git-report");
for (const name of Object.keys(gitTools)) {
  record.case(`${name}: meta`, "meta", { tool: name }, () => {
    const tool = gitTools[name]!();
    return { name: tool.name, description: tool.description, inputSchema: tool.inputSchema };
  });
}
for (const name of ["agent_status", "learning_stats", "switch_personality", "create_personality"]) {
  record.case(`${name}: meta`, "meta", { tool: name }, () => describe(name));
}
for (const [name, scenario] of gitCases) await record.caseAsync(name, "git", scenario, () => runGitScenario(scenario));
for (const [name, scenario] of reportCases) await record.caseAsync(name, "report", scenario, () => runReportScenario(scenario));
for (const [name, steps] of limiterCases) record.case(name, "limiter", steps, () => runLimiter(steps));
for (const [name, input] of sectionCases) record.case(name, "section", input, () => runSection(input));
record.write();

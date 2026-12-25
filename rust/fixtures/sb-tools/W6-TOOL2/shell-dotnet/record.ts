// Records shell_exec, dotnet_build and dotnet_test of `src/agents/tools` at their public surface.
import { recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { join } from "node:path";
import { createLogger } from "../../../../../src/utils/logger.js";
import { predicateExitCodes, sensitiveCommandPaths } from "../../../../../src/agents/tools/shell-exec.js";
import { parseBuildOutput, parseTrxReport } from "../../../../../src/agents/tools/dotnet-tools.js";
import { cases, linuxCases, pure } from "./cases.js";
import { describe, run } from "./world.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const record = recorder("sb-tools/W6-TOOL2/shell-dotnet");
for (const tool of ["shell_exec", "dotnet_build", "dotnet_test"]) record.case(`${tool}: meta`, "meta", { tool }, () => describe(tool));
const calls: Record<string, (input: any) => unknown> = {
  predicate: (i) => [...predicateExitCodes(i.command)],
  scan: (i) => sensitiveCommandPaths(i.command, i.cwd, { env: i.env, home: i.home, cmd: i.cmd }),
  build_output: (i) => parseBuildOutput(i.output),
  trx: (i) => parseTrxReport(i.xml),
};
for (const [name, op, input] of pure) record.case(name, op, input, () => calls[op]!(input));
for (const [name, scenario] of cases) await record.caseAsync(name, "run", scenario, () => run(scenario));
record.write();

const linux = recorder("sb-tools/W6-TOOL2/shell-dotnet/linux");
for (const [name, scenario] of linuxCases) await linux.caseAsync(name, "run", scenario, () => run(scenario));
linux.write(process.env.SB_REPLAY_OUT!.replace(/\.json$/, ".linux.json"));

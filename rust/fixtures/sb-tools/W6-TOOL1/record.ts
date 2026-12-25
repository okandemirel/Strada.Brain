// Records the file, search and document tools of `src/agents/tools` at their public surface.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { createLogger } from "../../../../src/utils/logger.js";
import { cases, linuxCases, tools } from "./cases.js";
import { describe, run } from "./world.js";

// The tools that log do it as in the product, where the logger is up.
createLogger("error", join(process.env.HOME!, "w6.log"));

// The order `glob` answers in is the order the threads finish in; one thread gives one order.
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, process.argv[1]!], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}

const record = recorder("sb-tools/W6-TOOL1");
for (const name of tools) record.case(`${name}: meta`, "meta", { tool: name }, () => describe(name));
for (const [name, scenario] of cases) await record.caseAsync(name, "call", scenario, () => run(scenario));
record.write();

const linux = recorder("sb-tools/W6-TOOL1/linux");
for (const [name, scenario] of linuxCases) await linux.caseAsync(name, "call", scenario, () => run(scenario));
linux.write(process.env.SB_REPLAY_OUT!.replace(/\.json$/, ".linux.json"));

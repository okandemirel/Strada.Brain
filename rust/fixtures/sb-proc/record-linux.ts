// The cases whose answer is Linux's own.
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { linux } from "./scenarios.js";
import { runReal } from "./world.js";

const record = recorder("sb-proc/linux");
for (const [name, scenario] of linux) {
  const result = await runReal(scenario);
  record.case(name, "real", scenario, () => result);
}
record.write();

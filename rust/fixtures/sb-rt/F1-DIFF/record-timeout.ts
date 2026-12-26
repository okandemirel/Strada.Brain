// What a Node process whose pending work includes `AbortSignal.timeout` has done when it ends:
// the delays of the signal and, where there is one, of a plain timer beside it.
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";

const cases = [
  { signal: 60000, timer: null, listened: false },
  { signal: 60000, timer: null, listened: true },
  { signal: 20, timer: null, listened: true },
  { signal: 20, timer: 120, listened: true },
  { signal: 60000, timer: 20, listened: true },
].map((given) => {
  const program = `
    const signal = AbortSignal.timeout(${given.signal});
    const log = [];
    ${given.listened ? 'signal.addEventListener("abort", () => log.push("abort"));' : ""}
    ${given.timer === null ? "" : `setTimeout(() => log.push("timer"), ${given.timer});`}
    process.on("exit", () => console.log(JSON.stringify({ log, aborted: signal.aborted })));
  `;
  const run = spawnSync(process.execPath, ["-e", program], { encoding: "utf8", timeout: 30000 });
  if (run.status !== 0) throw new Error(`node ended with ${run.status}: ${run.stderr}`);
  return { ...given, ...(JSON.parse(run.stdout) as object) };
});
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(cases, null, 2)}\n`);

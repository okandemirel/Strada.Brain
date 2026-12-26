// The order in which `LearningQueue` goes on after an item, against other work that is pending.
// The queue runs as the product runs it, compiled and under plain Node: the recorder's own module
// hooks would change how long `import()` takes.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformSync } from "esbuild";

const root = mkdtempSync(join(tmpdir(), "queue-"));
mkdirSync(join(root, "learning", "pipeline"), { recursive: true });
mkdirSync(join(root, "utils"));
writeFileSync(join(root, "package.json"), '{"type":"module"}');
const source = readFileSync("src/learning/pipeline/learning-queue.ts", "utf8");
writeFileSync(join(root, "learning", "pipeline", "learning-queue.js"), transformSync(source, { loader: "ts", format: "esm" }).code);
writeFileSync(
  join(root, "utils", "logger.js"),
  `const logger = { debug: (m, f) => globalThis.log.push("debug " + f.error), warn: () => {} };
export const getLogger = () => logger;
export const getLoggerSafe = () => logger;
`,
);
writeFileSync(
  join(root, "run.js"),
  `import { LearningQueue } from "./learning/pipeline/learning-queue.js";
const scenario = JSON.parse(process.argv[2]);
const log = (globalThis.log = []);
const queue = new LearningQueue();
const item = (spec, i) => async () => {
  log.push("start " + i);
  for (let k = 0; k < spec.awaits; k++) await 0;
  log.push("end " + i);
  if (spec.fails) throw new Error("boom " + i);
};
const turns = async () => { for (let n = 1; n <= scenario.turns; n++) { await 0; log.push("turn " + n); } };
setImmediate(() => log.push("immediate"));
scenario.items.forEach((spec, i) => queue.enqueue(item(spec, i), { durable: spec.durable === true }));
const other = turns();
const report = scenario.shutdown ? queue.shutdown().then(() => log.push("shut down")) : null;
await other;
await report;
await new Promise((resolve) => setTimeout(resolve, 20));
console.log(JSON.stringify(log));
`,
);

const fail = { fails: true, awaits: 0 };
const ok = { fails: false, awaits: 0 };
const slow = { fails: true, awaits: 3 };
const cases = [
  { items: [fail, ok], shutdown: false },
  { items: [ok, ok, ok], shutdown: false },
  { items: [fail, fail, fail], shutdown: false },
  { items: [slow, ok, slow, ok], shutdown: false },
  { items: [ok], shutdown: false },
  { items: [fail], shutdown: false },
  { items: [{ ...fail, durable: true }, { ...fail, durable: true }], shutdown: true },
  { items: [{ ...slow, durable: true }, ok, { ...ok, durable: true }], shutdown: true },
  { items: [{ ...fail, durable: true }], shutdown: true },
].map((given) => {
  const scenario = { ...given, turns: 40 };
  const run = spawnSync(process.execPath, [join(root, "run.js"), JSON.stringify(scenario)], { encoding: "utf8" });
  if (run.status !== 0) throw new Error(run.stderr);
  return { scenario, log: JSON.parse(run.stdout) as string[] };
});
rmSync(root, { recursive: true, force: true });
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(cases)}\n`);

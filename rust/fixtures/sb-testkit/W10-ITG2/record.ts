// Records the golden runs of the original: its own golden test files, run with every `runGolden`
// dumped (see record-setup.ts). Each run's folders are masked, innermost first.
import { spawnSync } from "node:child_process";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";
import { chmodSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { delimiter, join } from "node:path";

const home = realpathSync(process.env["HOME"]!);
const dumps = join(home, "dumps");
mkdirSync(dumps);
// No program that signs in, installs or publishes is ever the real one.
const fakes = join(home, "fakes");
mkdirSync(fakes);
for (const name of ["claude", "codex", "gh", "npm", "dotnet"]) {
  standIn(fakes, name, "exit 1\n");
}

const repository = process.cwd();
const run = spawnSync(
  process.execPath,
  [
    join(repository, "node_modules/vitest/vitest.mjs"),
    "run",
    "--config",
    join(import.meta.dirname, "record.config.ts"),
    "src/tests/integration/golden-run.test.ts",
    "src/tests/integration/golden-run-failover.test.ts",
    "src/tests/integration/golden-run-recovery.test.ts",
  ],
  {
    cwd: repository,
    stdio: "inherit",
    env: { ...process.env, PATH: `${fakes}${delimiter}${process.env["PATH"]}`, SB_GOLDEN_DUMP: dumps },
  },
);
if (run.status !== 0) throw new Error(`vitest ended with ${run.status}`);

const escaped = (text: string): string => JSON.stringify(text).slice(1, -1);
const runs = readdirSync(dumps).map((file) => {
  let text = readFileSync(join(dumps, file), "utf8");
  const { folders } = JSON.parse(text) as { folders: Array<[string, string]> };
  for (const [folder, mark] of folders) text = text.split(escaped(folder)).join(mark);
  const value = JSON.parse(text) as { test: string; name: string; folders?: unknown };
  delete value.folders;
  return value;
});
runs.sort((a, b) => (`${a.test} ${a.name}` < `${b.test} ${b.name}` ? -1 : 1));
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(runs, null, 1)}\n`);

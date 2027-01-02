// What `src/index.ts` logs for a start that fails on something that is no `AppError`: the fields
// of the line, and what its `stack` begins with. The frames that follow are JavaScript's own.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-APP1/log-stack.ts \
//     rust/fixtures/sb-app/W12-APP1/log-stack.json
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/log-stack");
const home = realpathSync(process.env["HOME"]!);
const root = join(home, "root");
mkdirSync(root);
// A file where the folder of the runtime locks belongs.
writeFileSync(join(root, ".strada"), "");

rec.case("the runtime lock has no folder", "start", { channel: "cli" }, () => {
  const log = join(home, "strada.log");
  spawnSync(process.execPath, ["--import", "tsx", "src/index.ts", "start", "--channel", "cli"], {
    encoding: "utf8",
    timeout: 60_000,
    env: {
      ...process.env,
      STRADA_HOME: root,
      STRADA_SOURCE_CHECKOUT: "false",
      LOG_FILE: log,
      ANTHROPIC_API_KEY: "invented",
      PROVIDER_CHAIN: "claude",
      UNITY_PROJECT_PATH: home,
    },
  });
  const lines = readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  const line = lines.find((l) => l.message === "Unexpected error during startup")!;
  const place = (text: string) => text.split(home).join("<home>");
  return {
    keys: Object.keys(line).sort(),
    error: place(line.error),
    stackBegins: place(line.stack.split("\n")[0]),
  };
});
rec.write();

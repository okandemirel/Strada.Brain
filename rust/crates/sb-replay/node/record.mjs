#!/usr/bin/env node
// Runs a recording script (TypeScript or JavaScript) against the original, in a throwaway home,
// with a scrubbed environment and no network, and leaves its cases in the fixture file.
//
//   node rust/crates/sb-replay/node/record.mjs <script.ts> <fixture.json> [--tz <zone>]
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const args = process.argv.slice(2);
const at = args.indexOf("--tz");
const tz = at >= 0 ? args.splice(at, 2)[1] : "UTC";
if (args.length !== 2) {
  console.error("usage: record.mjs <script> <fixture.json> [--tz <zone>]");
  process.exit(2);
}
const [script, out] = args.map((path) => resolve(path));
const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const sandbox = pathToFileURL(fileURLToPath(new URL("./sandbox.mjs", import.meta.url))).href;
const home = mkdtempSync(join(tmpdir(), "sb-replay-"));
try {
  const run = spawnSync(process.execPath, ["--import", "tsx", "--import", sandbox, script], {
    cwd: repository,
    stdio: "inherit",
    env: {
      PATH: process.env.PATH,
      HOME: home,
      USERPROFILE: home,
      STRADA_HOME: join(home, ".strada"),
      TMPDIR: home,
      TZ: tz,
      LANG: "en_US.UTF-8",
      SB_REPLAY_OUT: out,
      // Draws other inputs than the fixture holds, to check a port against ones it never saw.
      ...(process.env.SB_SEED === undefined ? {} : { SB_SEED: process.env.SB_SEED }),
    },
  });
  // A recorded key, invented as it is, must not look like a leak in a public repository.
  const escape = fileURLToPath(new URL("./escape-keys.ts", import.meta.url));
  const keys = run.status === 0 ? spawnSync(process.execPath, ["--import", "tsx", escape, out], { cwd: repository, stdio: "inherit" }) : run;
  process.exitCode = keys.status ?? 1;
} finally {
  rmSync(home, { recursive: true, force: true });
}

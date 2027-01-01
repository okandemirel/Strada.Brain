#!/usr/bin/env node
// Runs a recording script (TypeScript or JavaScript) against the original, in a throwaway home,
// with a scrubbed environment and no network, and leaves its cases in the fixture file, packed
// when it is large.
//
//   node rust/crates/sb-replay/node/record.mjs <script.ts> <fixture.json> [--tz <zone>]
import { spawnSync } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { settle } from "./pack.mjs";

const args = process.argv.slice(2);
const at = args.indexOf("--tz");
const tz = at >= 0 ? args.splice(at, 2)[1] : "UTC";
if (args.length !== 2) {
  console.error("usage: record.mjs <script> <fixture.json> [--tz <zone>]");
  process.exit(2);
}
// The fixture is named as `.json`; over the limit it is left as `.json.zst` (pack.mjs).
const [script, out] = args.map((path) => resolve(path.replace(/\.json\.zst$/, ".json")));
const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const sandbox = pathToFileURL(fileURLToPath(new URL("./sandbox.mjs", import.meta.url))).href;
const windows = process.platform === "win32";
const made = mkdtempSync(join(tmpdir(), "sb-replay-"));
// On Windows without the 8.3 short names a temp folder may be given with.
const home = windows ? realpathSync.native(made) : made;
// Windows' `os.tmpdir()` reads TEMP, not TMPDIR, and starting a program there takes the other two.
const system = windows
  ? { TEMP: home, TMP: home, SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec, PATHEXT: process.env.PATHEXT }
  : {};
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
      ...system,
      TZ: tz,
      LANG: "en_US.UTF-8",
      SB_REPLAY_OUT: out,
      // Draws other inputs than the fixture holds, to check a port against ones it never saw.
      ...(process.env.SB_SEED === undefined ? {} : { SB_SEED: process.env.SB_SEED }),
      // `rust/ci/record-windows.mjs` built it, for a recorder's `sh` stand-ins.
      ...(process.env.SB_SH_SHIM === undefined ? {} : { SB_SH_SHIM: process.env.SB_SH_SHIM }),
    },
  });
  // A recorded key, invented as it is, must not look like a leak in a public repository.
  const escape = fileURLToPath(new URL("./escape-keys.ts", import.meta.url));
  const keys = run.status === 0 ? spawnSync(process.execPath, ["--import", "tsx", escape, out], { cwd: repository, stdio: "inherit" }) : run;
  // Some scripts write a sibling too (`<name>.linux.json`): in the fixtures, the whole folder.
  if (keys.status === 0) {
    const folder = realpathSync(dirname(out)) + sep;
    settle(folder.startsWith(realpathSync(join(repository, "rust", "fixtures")) + sep) ? folder : out);
  }
  process.exitCode = keys.status ?? 1;
} finally {
  try {
    rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  } catch (error) {
    // Windows may still hold a file open there; what was recorded stands.
    if (!windows) throw error;
  }
}

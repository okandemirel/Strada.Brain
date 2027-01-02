// Records what a headless Chromium sees of the original daemon's portal, step by step
// (`drive.mjs`). The browser and the daemon need loopback and listeners of their own, so they run
// as a process with its own environment, outside the fence this script runs in; the daemon is
// given no real endpoint, its model is a local one and its `git` cannot reach a remote.
//
//   npm ci && npm --prefix web-portal ci && npm --prefix web-portal run build
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-PORT1/record.ts \
//        rust/fixtures/sb-web/W12-PORT1/portal.json
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const folder = mkdtempSync(join(tmpdir(), "portal-"));
const out = join(folder, "original.json");
const env: Record<string, string> = { PATH: process.env["PATH"]!, HOME: process.env["HOME"]!, TMPDIR: tmpdir(), TZ: "UTC", LANG: "en_US.UTF-8" };
for (const name of ["SB_BROWSER_EXECUTABLE", "SB_PORTAL_WAIT_MS", "PLAYWRIGHT_BROWSERS_PATH"]) {
  if (process.env[name] !== undefined) env[name] = process.env[name]!;
}
try {
  const run = spawnSync(process.execPath, [join(here, "drive.mjs"), "original", out], { env, stdio: "inherit" });
  if (run.status !== 0) throw new Error(`the drive ended with ${run.status ?? run.signal}`);
  writeFileSync(process.env["SB_REPLAY_OUT"]!, readFileSync(out, "utf8"));
} finally {
  rmSync(folder, { recursive: true, force: true });
}

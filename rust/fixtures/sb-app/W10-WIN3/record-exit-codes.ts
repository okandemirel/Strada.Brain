// Records how the supervisor (`src/gateway/daemon.ts`) says its child ended, for a child that
// leaves with each of these codes: `lastExit` of the marker it writes when it gives up.
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const home = mkdtempSync(join(tmpdir(), "exits-"));
process.env["STRADA_SOURCE_CHECKOUT"] = "false";
process.env["STRADA_HOME"] = home;
const { createLogger } = await import("../../../../src/utils/logger.js");
const { Daemon } = await import("../../../../src/gateway/daemon.js");
const { supervisorDeathMarkerPath } = await import("../../../../src/core/boot-report.js");
createLogger("error", join(home, "log.txt"));

const record = recorder("sb-app/W10-WIN3/exit-codes");
const child = join(home, "child.mjs");
writeFileSync(child, "process.exit(Number(process.argv[2]));\n");

// The fifth is an access violation's, 0xC0000005, and the last an unhandled Ctrl+C's.
for (const code of [0, 7, 256, -1, -1073741819, -1073741510]) {
  await record.caseAsync(`exit ${code}`, "exit", code, async () => {
    const marker = supervisorDeathMarkerPath();
    if (!marker.startsWith(home)) throw new Error(`not in the throwaway home: ${marker}`);
    rmSync(marker, { force: true });
    await new Daemon({ entryPoint: child, args: [String(code)], maxRestarts: 0 }).start();
    while (!existsSync(marker)) await new Promise((done) => setTimeout(done, 20));
    await new Promise((done) => setTimeout(done, 20));
    return (JSON.parse(readFileSync(marker, "utf8")) as { lastExit: unknown }).lastExit;
  });
}
record.write();
process.exitCode = 0;
setTimeout(() => process.exit(0), 200);

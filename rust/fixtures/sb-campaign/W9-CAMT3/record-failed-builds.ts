// What the boot stage's buildEvidenceFromToolResult makes of the failed phone and desktop builds
// of campaign-manager.test.ts (`failedBuild`, from line 11734), for a run named "RUN-ID".
import { buildEvidenceFromToolResult } from "../../../../src/core/bootstrap-stages/stage-runtime.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const TIDE = "Assets/Scripts/Shell.cs(4,2): error CS0103: The name 'Tide' does not exist in the current context";
const missing = (platform: string) => `build target ${platform} is not supported by this Editor install — the ${platform} build support module is missing`;
const record = recorder("sb-campaign/W9-CAMT3 (failed builds)");
for (const [name, platform, exitCode, error, iosSdk] of [
  ["no SDK stated", "ios", 0, "the build result does not state the iOS SDK: update Strada.Core."],
  ["no android module", "android", 23, missing("android")],
  ["no ios module", "ios", 23, missing("ios")],
  ["no ios module, simulator", "ios", 23, missing("ios"), "simulator"],
  ["compiler, windows", "windows", 22, TIDE],
  ["compiler, simulator", "ios", 22, TIDE, "simulator"],
  ["compiler again, simulator", "ios", 22, "CS0103: Tide does not exist", "simulator"],
] as [string, string, number, string, string?][]) {
  record.case(name, "failedBuild", { platform, exitCode, error, iosSdk: iosSdk ?? null }, () =>
    buildEvidenceFromToolResult({
      isError: true,
      content:
        `PLAYER BUILD FAILED.\n\n\`\`\`json\n${JSON.stringify({
          ok: false,
          reasons: [error, `Unity exited ${exitCode}`],
          result: { built: false, exitCode, target: platform, scenes: [], errors: [error], ...(iosSdk ? { iosSdk } : {}) },
          artifact: null,
        })}\n\`\`\`` +
        `\n\n\`\`\`strada-evidence\n${JSON.stringify({
          schemaVersion: 1, runId: "RUN-ID", kind: "player-build", medium: "builder", revision: "", target: platform,
          execution: { completed: true, exitCode, timedOut: false },
        })}\n\`\`\``,
    }));
}
record.write();
